//! DWG objects → `spri_model::Project`.
//!
//! Input is the typed output of [`crate::dwg`]; the mapping follows the field
//! meanings documented for the DWG objects.
//!
//! ## Geometry and topology
//!
//! The drawing stores each pipe as a start point `p1`, a **unit direction**
//! `p2` and the length. The end point is therefore
//! `p1 + laenge × p2`. Pipes connect where their endpoints coincide; the
//! stored `knotennummerStart/End` is kept as the node's presentation number
//! when it is not `-1`. This reconstructs the graph from geometry even in the
//! demo drawings, where every node number is `-1`.
//!
//! Everything that cannot be mapped is recorded in the [`ImportReport`]; the
//! raw project fields are additionally kept in [`Project::legacy`].

use std::collections::{BTreeMap, BTreeSet, HashMap};

use spri_model::{
    Density, DesignArea, Emitter, EmitterConnection, EmitterKind, FittingCount, FittingKind, Flow,
    GeometrySource, KFactor, Length, Node, Pipe, PipeRole, Pressure, Project, ProtectionColumn,
    Pump, Supply, SupplyKind, Valve, ValveKind, Viscosity,
};

use crate::dwg::{
    Point3, SpricadFitting, SpricadObject, SpricadPipe, SpricadProjectData, SpricadRecord,
    SpricadSprinkler, SpricadSprinklerBase,
};
use crate::import::ids::ImportIds;
use crate::import::report::{ImportReport, ImportResult, Severity};

/// Rounding of the node-merge key: 0.1 mm in drawing metres.
const NODE_KEY_DECIMALS: usize = 4;

/// Maximum distance (metres) at which a symbol is considered to sit on a pipe.
const ATTACH_TOLERANCE_M: f64 = 1e-3;

/// Maximum distance (metres) at which two pipe ends are the same node.
const NODE_MERGE_TOLERANCE_M: f64 = 1e-3;

/// Legacy key of the imported sprinklers the drawing marks inactive
/// (`aktiviert = 0`): a JSON array of emitter ids. The model has no active
/// flag; the drawing import sets these heads' stamps inactive.
pub const INACTIVE_EMITTERS_KEY: &str = "dwg.import.inactive_emitters";

/// Import one drawing's decoded records.
///
/// The project is deterministic: the same records always produce the same ids
/// ([`ImportIds`]) and the same network order.
pub fn import(records: &[SpricadRecord]) -> ImportResult {
    let ids = ImportIds::from_debug(&records);
    let mut builder = Builder {
        project: Project::new(),
        ids,
        node_keys: HashMap::new(),
        emitter_area: BTreeMap::new(),
        inactive_emitters: Vec::new(),
        report: ImportReport::default(),
        unmapped: BTreeSet::new(),
        project_data: None,
        handles: HashMap::new(),
        attachment_points: Vec::new(),
        elevation_constraints: Vec::new(),
        pipe_order: 0,
        legacy_sources: records
            .iter()
            .filter(|record| !record.legacy_payload.is_empty())
            .map(|record| {
                (
                    record.handle,
                    LegacySource {
                        type_code: record.legacy_type_code.unwrap_or(0),
                        object_id: record.legacy_object_id,
                        flag: record.legacy_flag,
                        layer: record.layer.clone(),
                        payload: record.legacy_payload.clone(),
                        elements: Vec::new(),
                    },
                )
            })
            .collect(),
    };

    // Project data first: its header selects units/areas for the elements.
    for record in records {
        if let SpricadObject::ProjectData(data) = &record.object {
            builder.apply_project_data(data.as_ref());
            builder.project_data = Some(data.as_ref().clone());
            builder.record_legacy_element(record.handle, "project");
        }
    }

    // Connection points of every symbol: pipes are split there so the graph
    // stays connected (the interactive apply path does the same).
    for record in records {
        let point = match &record.object {
            SpricadObject::Sprinkler(sprinkler) => Some(sprinkler.curve.p1),
            SpricadObject::Hydrant(hydrant) => Some(hydrant.curve.p1),
            SpricadObject::Fitting(fitting) => Some(fitting.curve.p1),
            SpricadObject::Pump(pump) => Some(pump.curve.p1),
            _ => None,
        };
        if let Some(point) = point {
            builder.attachment_points.push(point);
        }
    }

    // Pipes first: symbols need the pipe nodes (and the split points) to exist.
    for record in records {
        match &record.object {
            SpricadObject::Pipe(pipe) => builder.add_pipe(record, pipe, false),
            SpricadObject::BranchPipe(pipe) => builder.add_pipe(record, pipe, true),
            _ => {}
        }
    }
    for record in records {
        match &record.object {
            SpricadObject::Sprinkler(sprinkler) => builder.add_sprinkler(record, sprinkler),
            SpricadObject::Hydrant(hydrant) => builder.add_hydrant(record, hydrant),
            SpricadObject::Fitting(fitting) => builder.add_fitting(record, fitting),
            SpricadObject::Pump(pump) => builder.add_pump(record, pump),
            _ => {}
        }
    }

    builder.report_legacy_payloads(records);
    builder.trim_dead_ends();
    builder.finish_areas();
    builder.finish_supply();
    // The legacy pipe record stores the true 3D length and direction; the
    // drawn LINE can be shorter. The graph stays as drawn, the hydraulic
    // length and the elevations follow the stored geometry.
    builder.apply_stored_elevations();
    builder.finish_legacy();
    ImportResult {
        project: builder.project,
        report: builder.report,
    }
}

// ---------------------------------------------------------------------------
// Builder
// ---------------------------------------------------------------------------

struct Builder {
    project: Project,
    ids: ImportIds,
    /// Geometry key → node id, so coincident pipe ends share one node.
    node_keys: HashMap<String, spri_model::NodeId>,
    /// Emitter id → design-area number it belongs to.
    emitter_area: BTreeMap<spri_model::EmitterId, i32>,
    /// Sprinklers the drawing marks inactive (`aktiviert = 0`), written to
    /// [`INACTIVE_EMITTERS_KEY`].
    inactive_emitters: Vec<spri_model::EmitterId>,
    report: ImportReport,
    /// `(class, field)` pairs already reported, so the report stays readable.
    unmapped: BTreeSet<(&'static str, &'static str)>,
    project_data: Option<SpricadProjectData>,
    /// Source handle → model node id (for pump/supply/floors).
    handles: HashMap<u64, spri_model::NodeId>,
    /// Points where sprinklers/hydrants/fittings/pumps connect; pipes are
    /// split at these so every symbol sits on a node.
    attachment_points: Vec<Point3>,
    /// `(start, end, Δz)` from the stored legacy pipe geometry
    /// (`Δz = stored_length × unit direction z`). Applied after the graph is
    /// complete.
    elevation_constraints: Vec<(spri_model::NodeId, spri_model::NodeId, f64)>,
    /// Counter for [`Pipe::source_order`], advanced once per source pipe in
    /// DWG handle order.
    pipe_order: u64,
    /// Verbatim legacy `POLYDATA` record per source handle.
    /// The exporter writes these bytes back and patches only the fields the
    /// model owns, so unknown payload bytes survive a round trip.
    legacy_sources: BTreeMap<u64, LegacySource>,
}

/// One `IDAT0792` payload kept for the drawing writer.
struct LegacySource {
    /// `POLYDATA` type code (`51`…`61`).
    type_code: i16,
    /// Per-drawing object id.
    object_id: i16,
    /// Flag / node number.
    flag: i16,
    /// Layer of the carrier entity.
    layer: String,
    /// Verbatim payload (inner `POLYDATA-VERSION` header included).
    payload: Vec<u8>,
    /// Model element ids (UUID strings) this record became; `"project"` for
    /// the project-data record. A split source pipe lists every piece.
    elements: Vec<String>,
}

impl Builder {
    fn note(
        &mut self,
        severity: Severity,
        element: Option<String>,
        code: &'static str,
        message: String,
    ) {
        self.report.push(severity, element, code, message);
    }

    /// Remember which model element a legacy source record became.
    fn record_legacy_element(&mut self, handle: u64, element: impl std::fmt::Display) {
        let Some(source) = self.legacy_sources.get_mut(&handle) else {
            return;
        };
        let key = element.to_string();
        if !source.elements.contains(&key) {
            source.elements.push(key);
        }
    }

    /// Report one field that has no model target, once per class.
    fn unmapped(&mut self, class: &'static str, field: &'static str, detail: impl Into<String>) {
        if self.unmapped.insert((class, field)) {
            self.report.push(
                Severity::Unmapped,
                Some(class.to_string()),
                "unmapped-dwg-field",
                format!("{class}.{field}: {}", detail.into()),
            );
        }
    }

    /// Node for a symbol point: the pipe node there, else the nearest node.
    ///
    /// Drawings can place a symbol a little beside the pipe (one demo has five
    /// such sprinklers). Snapping to the nearest node
    /// keeps the imported graph connected instead of adding an isolated node;
    /// the offset is reported.
    fn node_for_symbol(&mut self, point: Point3, handle: u64) -> spri_model::NodeId {
        if let Some(id) = self.node_within(point, NODE_MERGE_TOLERANCE_M) {
            return id;
        }
        let nearest = self
            .project
            .network
            .nodes
            .values()
            .filter_map(|node| {
                node.position
                    .map(|position| (node.id, geometric_length(position, point)))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1));
        let Some((id, distance)) = nearest else {
            return self.node_at(point, None);
        };
        self.note(
            Severity::Guessed,
            Some(format!("symbol {handle:#x}")),
            "symbol-snapped-to-nearest-node",
            format!("symbol is {distance:.3} m beside the pipe; attached to the nearest node"),
        );
        id
    }

    /// Existing node within `tolerance` metres of `point`.
    fn node_within(&self, point: Point3, tolerance: f64) -> Option<spri_model::NodeId> {
        self.project
            .network
            .nodes
            .values()
            .filter_map(|node| {
                node.position
                    .map(|position| (node.id, geometric_length(position, point)))
            })
            .filter(|(_, distance)| *distance <= tolerance)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(id, _)| id)
    }

    /// Node at a drawing point, merging coincident endpoints (0.1 mm).
    fn node_at(&mut self, point: Point3, number: Option<i32>) -> spri_model::NodeId {
        let key = node_key(point);
        if let Some(id) = self.node_keys.get(&key) {
            return *id;
        }
        if let Some(id) = self.node_within(point, NODE_MERGE_TOLERANCE_M) {
            self.node_keys.insert(key, id);
            return id;
        }
        let id = self.ids.node(&key);
        let present_number = number.filter(|value| *value >= 0);
        let mut node = Node::new(
            id,
            present_number
                .map(|value| value.to_string())
                .unwrap_or_else(|| format!("K{}", self.node_keys.len() + 1)),
        );
        node.position = Some(point);
        node.elevation = Length::from_m(point[2]);
        node.geometry_source = GeometrySource::Stored;
        self.node_keys.insert(key, id);
        self.project.network.nodes.insert(id, node);
        id
    }

    fn apply_project_data(&mut self, data: &SpricadProjectData) {
        {
            let header = &mut self.project.header;
            header.project_number = data.project_number.clone();
            header.operator = data.operator1.clone();
            header.object_name = data.object.clone();
            header.building_name = data.building.clone();
            header.date = data.date.clone();
            header.clerk = data.clerk.clone();
            header.hazard_class = data.hazard.clone();
            header.storage_type = data.storage_type.clone();
            header.pipe_standard = data.pipe_standard.clone();
            header.deluge_description = data.deluge_description.clone();
            header.deluge_size = data.deluge_size.clone();
            header.set_dat_method(data.calculation_method);
            if data.fluid_density.is_finite() && data.fluid_density > 0.0 {
                header.fluid_density = Density::from_kg_m3(data.fluid_density);
            }
            if data.viscosity.is_finite() && data.viscosity > 0.0 {
                header.fluid_viscosity = Viscosity::from_mm2_s(data.viscosity);
            }
            if data.design_area_number > 0 {
                header.active_area_number = data.design_area_number.to_string();
            }
            header.foam_enabled = data.foam_system;
        }
        if data.operator2.trim().is_empty() && data.operator3.trim().is_empty() {
            // Nothing else to do.
        } else {
            self.note(
                Severity::Info,
                Some("ItDbProjectData".to_string()),
                "project-operator-lines",
                format!(
                    "operator lines 2/3: {:?} / {:?}",
                    data.operator2, data.operator3
                ),
            );
        }
        if data.units != 6 {
            self.note(
                Severity::Guessed,
                Some("ItDbProjectData".to_string()),
                "units-not-metres",
                format!(
                    "Einheit = {} (not 6 = metres); coordinates and lengths are imported as stored",
                    data.units
                ),
            );
        }
        if data.area_favourability != 0 {
            self.project.header.active_area_favourability =
                spri_model::AreaFavourability::LeastFavourable;
        } else {
            self.project.header.active_area_favourability =
                spri_model::AreaFavourability::MostFavourable;
        }
        if !data.hydrant_water_text.trim().is_empty() {
            if let Ok(value) = data.hydrant_water_text.trim().parse::<f64>() {
                self.project.header.hydrant_water_l_min = value;
            }
        }
        if data.hydrant_pipe_number > 0 {
            self.project.header.hydrant_pipe_number = data.hydrant_pipe_number.to_string();
        }
        if data.hydrant_sprinkler_number > 0 {
            self.project.header.hydrant_sprinkler_number =
                data.hydrant_sprinkler_number.to_string();
        } else if data.hydrant_sprinkler_number < 0 {
            // `-1` is the legacy "none" marker; do not invent a number.
            self.note(
                Severity::Info,
                Some("ItDbProjectData".to_string()),
                "hydrant-sprinkler-none",
                "hydrant sprinkler number is -1 (none)".to_string(),
            );
        }
        if data.results_start_page > 0 {
            self.project.header.results_start_page = data.results_start_page;
        }
        if data.pipe_list_start_page > 0 {
            self.project.header.pipe_list_start_page = data.pipe_list_start_page;
        }

        if data.version == 0 && data.conversion_table_id <= 0 {
            // Legacy AC1015 import: the older drawings use table ID 1.
            self.project.legacy.insert(
                "dwg.project.conversionTableID".to_string(),
                serde_json::json!(1),
            );
            self.project.header.c_value_default = 120.0;
        }
        for (field, value) in [
            ("anlagenart", data.system_type.to_string()),
            ("berechnungsart", data.calculation_method.to_string()),
            ("einheit", data.units.to_string()),
            ("wirkflaeche", data.area_favourability.to_string()),
            ("nrStartSeiteTabelle", data.results_start_page.to_string()),
            (
                "nrStartSeiteRohrListe",
                data.pipe_list_start_page.to_string(),
            ),
            ("conversionTableID", data.conversion_table_id.to_string()),
            ("pumpenKennlinie", data.pump_curve_index.to_string()),
            ("nrWirkflaeche", data.design_area_number.to_string()),
            ("rohrNrHydrant", data.hydrant_pipe_number.to_string()),
            (
                "sprinklerNrHydrant",
                data.hydrant_sprinkler_number.to_string(),
            ),
            ("fluidDichte", data.fluid_density.to_string()),
            ("viskositaet", data.viscosity.to_string()),
            (
                "grenzwertPumpenKennlinie",
                data.pump_curve_limit.to_string(),
            ),
            ("schaumLoeschAnlage", data.foam_system.to_string()),
            ("calcPumpenKennlinie", data.calculate_pump_curve.to_string()),
            ("handseed", data.handle_seed.to_string()),
            (
                "guid",
                data.guid
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect::<String>(),
            ),
            ("gitterDefinition", data.grid_definition.clone()),
            (
                "resultLimits",
                format!(
                    "minQ={} maxQ={} minDp={} maxDp={} minV={} maxV={}",
                    data.result_limits[0],
                    data.result_limits[1],
                    data.result_limits[2],
                    data.result_limits[3],
                    data.result_limits[4],
                    data.result_limits[5]
                ),
            ),
            (
                "dataVersion",
                format!(
                    "{}.{}.{}",
                    data.data_version.major, data.data_version.build, data.data_version.version
                ),
            ),
            (
                "orgDataVersion",
                format!(
                    "{}.{}.{}",
                    data.original_data_version.major,
                    data.original_data_version.build,
                    data.original_data_version.version
                ),
            ),
        ] {
            // The legacy fallback above already stored table ID 1; the raw 0
            // of the 2012 payload must not overwrite it (it made every drawing
            // calculate with the EN 10255 default table, DN 32 = 35.9 mm
            // instead of 37.8 mm).
            let key = format!("dwg.project.{field}");
            if field == "conversionTableID" && self.project.legacy.contains_key(&key) {
                continue;
            }
            self.project
                .legacy
                .insert(key, serde_json::Value::String(value));
        }
        self.project.legacy.insert(
            "dwg.project.protectionColumns".to_string(),
            serde_json::json!(data
                .protection_columns
                .iter()
                .enumerate()
                .map(|(index, column)| {
                    serde_json::json!({
                        "column": index,
                        "storageHeightM": column.storage_height_m,
                        "waterApplicationMmMin": column.water_application_mm_min,
                        "designAreaM2": column.design_area_m2,
                        "maxProtectionAreaM2": column.max_protection_area_m2,
                        "sprinklerCount": column.sprinkler_count,
                        "additionalSprinklerCount": column.additional_sprinkler_count,
                        "hydraulicSprinklerCount": column.hydraulic_sprinkler_count,
                        "floorCount": column.floor_count,
                        "maxSpacingM": column.max_spacing_m,
                    })
                })
                .collect::<Vec<_>>()),
        );
        let floors: Vec<serde_json::Value> = data
            .floors
            .iter()
            .map(|floor| {
                serde_json::json!({
                    "id": floor.id,
                    "name1": floor.name1,
                    "name2": floor.name2,
                    "references": floor.references,
                })
            })
            .collect();
        self.project
            .legacy
            .insert("dwg.project.floors".to_string(), serde_json::json!(floors));
        for (field, value) in [
            ("rohrrauigkeit", &data.roughness_text),
            ("wassermengeFuerHydrant", &data.hydrant_water_text),
        ] {
            if !value.trim().is_empty() {
                self.project.legacy.insert(
                    format!("dwg.project.{field}"),
                    serde_json::Value::String(value.clone()),
                );
            }
        }
        if data.labels_pipe.flags.iter().any(|flag| *flag)
            || data.labels_branch.flags.iter().any(|flag| *flag)
            || data.labels_sprinkler.flags.iter().any(|flag| *flag)
        {
            self.project.legacy.insert(
                "dwg.project.labels".to_string(),
                serde_json::json!({
                    "pipe": data.labels_pipe.flags,
                    "branch": data.labels_branch.flags,
                    "sprinkler": data.labels_sprinkler.flags,
                }),
            );
        }
        for (index, column) in data.protection_columns.iter().enumerate() {
            if column.design_area_m2 > 0.0
                || column.water_application_mm_min > 0.0
                || column.sprinkler_count > 0
                || column.max_protection_area_m2 > 0.0
            {
                self.note(
                    Severity::Info,
                    Some("ItDbProjectData".to_string()),
                    "protection-column-stored",
                    format!(
                        "{}: density {} mm/min, area {} m², storage {} m, max spacing {} m",
                        ProtectionColumn::ALL[index].label(),
                        column.water_application_mm_min,
                        column.design_area_m2,
                        column.storage_height_m,
                        column.max_spacing_m
                    ),
                );
            }
        }
        self.unmapped(
            "ItDbProjectData",
            "unnamedStrings",
            "five unnamed strings at 0x90..0xb0 are kept only in the decoded record",
        );
        self.unmapped(
            "ItDbProjectData",
            "unnamed_108",
            format!("value {} has no model field", data.unnamed_108),
        );
    }

    fn add_pipe(&mut self, record: &SpricadRecord, pipe: &SpricadPipe, is_branch: bool) {
        let start = pipe.curve.p1;
        let end = pipe_end(pipe);
        let length = geometric_length(start, end);
        if !length.is_finite() || length <= 1e-9 {
            self.note(
                Severity::Unmapped,
                Some(format!("pipe {:#x}", record.handle)),
                "zero-length-pipe-skipped",
                "pipe has no length and was skipped".to_string(),
            );
            return;
        }
        self.pipe_order += 1;
        let source_order = self.pipe_order;

        // Split at every symbol that lies on this segment.
        let mut cuts: Vec<(f64, Point3)> = self
            .attachment_points
            .iter()
            .filter_map(|point| {
                segment_parameter(start, end, *point).map(|(t, distance)| (t, *point, distance))
            })
            .filter(|(t, _, distance)| {
                *distance <= ATTACH_TOLERANCE_M && *t > 1e-6 && *t < 1.0 - 1e-6
            })
            .map(|(t, point, _)| (t, point))
            .collect();
        cuts.sort_by(|a, b| a.0.total_cmp(&b.0));
        cuts.dedup_by(|a, b| (a.0 - b.0).abs() <= 1e-9);
        let mut points = Vec::with_capacity(cuts.len() + 2);
        points.push(start);
        points.extend(cuts.into_iter().map(|(_, point)| point));
        points.push(end);

        let pieces = points.len() - 1;
        // `laenge` from the legacy ROHR record — the length the calculation
        // uses. It can exceed the drawn LINE.
        let stored_length = pipe
            .base
            .legacy_stored_length_m
            .filter(|value| value.is_finite() && *value > 0.0)
            .unwrap_or(length);
        let role = if is_branch {
            PipeRole::Strangrohr
        } else {
            PipeRole::Verteilerleitung
        };
        let mut from = self.node_at(points[0], Some(pipe.base.node_start));
        for index in 0..pieces {
            let piece_start = points[index];
            let piece_end = points[index + 1];
            let to_number = if index + 1 == pieces {
                Some(pipe.base.node_end)
            } else {
                None
            };
            let to = self.node_at(piece_end, to_number);
            if from == to {
                from = to;
                continue;
            }
            let key = if pieces == 1 {
                format!("{:x}", record.handle)
            } else {
                format!("{:x}:{index}", record.handle)
            };
            let id = self.ids.pipe(key);
            let mut model = Pipe::new(id, pipe_number(pipe), from, to, role);
            model.nominal_dn = pipe.base.dn_mm.round() as i32;
            // Creation order for the node-entry order (the first entry decides
            // an elbow's price): `records` is walked in DWG handle order, one
            // order value per source pipe object.
            model.source_order = source_order;
            // Sign of the last stored calculation result. Diagnostic only: the
            // program reads its own current-run value for the tee orientation,
            // an imported drawing only has the previous run's.
            model.stored_flow_l_min = pipe.base.result_flow_l_min;
            if model.nominal_dn <= 0 {
                self.note(
                    Severity::Guessed,
                    Some(format!("pipe {:#x}", record.handle)),
                    "pipe-dn-missing",
                    "DN is not positive; nominal diameter left at 0".to_string(),
                );
            }
            let legacy = record.class.starts_with("IDAT0792");
            if legacy {
                // A legacy pipe carries **no** pipe-size series. The drawing's
                // project data names an AEQUIVAL table (`conversionTableID`),
                // and every fitting is priced from that table (`W` from its own
                // `W_` column). Attaching a built-in series here would override
                // the project table in `spri_calc::build`, so the model
                // deliberately leaves `material` empty.
                //
                // The inner diameter is still resolved here for the legacy
                // geometry display; a project table, when the calculation has
                // one, remains the one source at solve time.
                let series = legacy_series(model.nominal_dn);
                model.inner_diameter =
                    spri_catalog::variant_inner_diameter_mm("", series, model.nominal_dn)
                        .map(Length::from_mm)
                        .unwrap_or_else(|| Length::from_mm(model.nominal_dn as f64));
            } else {
                model.inner_diameter = spri_catalog::seamless_inner_diameter_mm(model.nominal_dn)
                    .map(Length::from_mm)
                    .unwrap_or_else(|| {
                        self.note(
                            Severity::Guessed,
                            Some(format!("pipe {:#x}", record.handle)),
                            "inner-diameter-from-dn",
                            format!(
                                "DN {} has no catalog inner diameter; DN used as inner diameter",
                                model.nominal_dn
                            ),
                        );
                        Length::from_mm(model.nominal_dn as f64)
                    });
            }
            // The stored length belongs to the complete drawn segment; a split
            // piece gets its proportional share (the graph stays as drawn, the
            // hydraulic length is the stored one).
            let piece_length = if pieces == 1 {
                stored_length
            } else {
                geometric_length(piece_start, piece_end) * stored_length / length
            };
            model.length = Length::from_m(piece_length);
            if pipe.base.legacy_stored_length_m.is_some() {
                // The stored unit direction `p2` (decoded from the drawn LINE)
                // gives the true elevation drop over the stored length.
                let dz = piece_length * pipe.curve.p2[2];
                self.elevation_constraints.push((from, to, dz));
            }
            if index == 0 {
                model.extra_equivalent_length = Length::from_m(pipe.base.extra_length_m.max(0.0));
                self.map_pipe_fittings(record, pipe, &mut model);
            }
            if pipe.base.c_value.is_finite() && pipe.base.c_value > 0.0 {
                model.c_factor = Some(pipe.base.c_value);
            }
            model.sub_number = if pieces > 1 {
                (index + 1).to_string()
            } else if pipe.base.sub_number > 0 {
                pipe.base.sub_number.to_string()
            } else {
                String::new()
            };
            model.geometry_source = GeometrySource::Stored;
            // Bends/tees are derived from the drawn geometry.
            model.automatic_fittings = true;
            self.project.network.pipes.insert(id, model);
            self.record_legacy_element(record.handle, id);
            from = to;
        }
        self.handles.insert(record.handle, from);

        if pipe.curve.name.trim().is_empty() {
            self.unmapped(
                "ItDbPipe",
                "curve.name",
                "empty pipe label; nothing to map (no model text)",
            );
        }
        if let Some(stored) = pipe.base.legacy_stored_length_m {
            if stored.is_finite() && (stored - length).abs() > 0.01 {
                self.note(
                    Severity::Info,
                    Some(format!("pipe {:#x}", record.handle)),
                    "legacy-length-differs-from-geometry",
                    format!(
                        "stored length {stored:.3} m differs from the drawn {length:.3} m; \
                         the stored length and elevation are used, the drawn line keeps the topology"
                    ),
                );
            }
        }
        if pipe.base.completion_number > 0 {
            self.unmapped(
                "ItDbPipe",
                "fertigNr",
                "completion/series number has no catalog-series mapping; the default series is used",
            );
        }
        if pipe.base.kind_code == -1 && !is_branch {
            self.note(
                Severity::Info,
                Some(format!("pipe {:#x}", record.handle)),
                "pipe-kind-code",
                "ItDbPipe kind code -1 mapped to Verteilerleitung".to_string(),
            );
        }
        if pipe.base.result_flow_l_min.abs() > 0.0
            || pipe.base.result_pressure_loss_bar.abs() > 0.0
            || pipe.base.result_velocity_m_s.abs() > 0.0
        {
            self.unmapped(
                "ItDbPipe",
                "storedResults",
                "stored result values are not imported (they are recalculated)",
            );
        }
        for field in ["unnamed_118", "kind_code", "unnamed_188", "unnamed_190"] {
            let present = match field {
                "unnamed_118" => pipe.base.unnamed_118_m != 0.0,
                "kind_code" => true,
                "unnamed_188" => pipe.base.unnamed_188.is_some(),
                _ => pipe.base.unnamed_190.is_some(),
            };
            if present {
                self.unmapped(
                    "ItDbPipe",
                    field,
                    "decoded but not part of the hydraulic model",
                );
            }
        }
        self.unmapped(
            "ItDbCurve",
            "x1/x2/x3/b1/b2",
            "curve bookkeeping has no model equivalent",
        );
        if !pipe.curve.components.is_empty() {
            self.unmapped(
                "ItDbCurve",
                "annotationComponents",
                format!(
                    "{} annotation component(s) are not imported",
                    pipe.curve.components.len()
                ),
            );
        }
    }

    fn map_pipe_fittings(&mut self, record: &SpricadRecord, pipe: &SpricadPipe, model: &mut Pipe) {
        let start = pipe.base.fitting_start;
        let end = pipe.base.fitting_end;
        if start > 0 {
            model
                .fittings
                .push(FittingCount::new(FittingKind::Sonstiges, start as u32));
        }
        if end > 0 {
            model
                .fittings
                .push(FittingCount::new(FittingKind::Sonstiges, end as u32));
        }
        if start > 0 || end > 0 {
            self.note(
                Severity::Guessed,
                Some(format!("pipe {:#x}", record.handle)),
                "fitting-code-guessed",
                format!(
                    "formstueckStart/End {start}/{end} mapped to 'Sonstiges' counts; \
                     the code table is not in the spec"
                ),
            );
        }
        if pipe.base.number_automatic {
            self.unmapped(
                "ItDbPipe",
                "nummerAutomatisch",
                "automatic numbering flag; the model numbers are presentation only",
            );
        }
    }

    fn add_sprinkler(&mut self, record: &SpricadRecord, sprinkler: &SpricadSprinkler) {
        let node = self.node_for_symbol(sprinkler.curve.p1, record.handle);
        self.handles.insert(record.handle, node);
        let id = self.ids.emitter(format!("{:x}", record.handle));
        let mut emitter = Emitter::new(
            id,
            emitter_number(&sprinkler.base),
            EmitterKind::Sprinkler,
            node,
        );
        emitter.type_name = Some("pendant".to_string());
        // The newer `ItDbSprinkler` stores the undrawn connection's DN and C in
        // its own block (`dNWertZuleitung`, `cWert`), not in the base the older
        // payload fills (DN 20 came in as 25, C 120 was dropped).
        let mut base = sprinkler.base.clone();
        if base.connection_nominal_dn <= 0
            && sprinkler.d188.is_finite()
            && sprinkler.d188 > 0.0
            && sprinkler.d188 <= 600.0
        {
            base.connection_nominal_dn = sprinkler.d188.round() as _;
            if base.connection_c_value <= 0.0 && sprinkler.d190.is_finite() && sprinkler.d190 > 0.0
            {
                base.connection_c_value = sprinkler.d190;
            }
        }
        self.apply_sprinkler_base(&mut emitter, &base, record.handle);
        emitter.label = sprinkler.curve.name.trim().to_string();
        if sprinkler.base.design_area_number > 0 {
            self.emitter_area
                .insert(id, sprinkler.base.design_area_number);
        }
        self.unmapped(
            "ItDbSprinkler",
            "sprayPoints",
            format!(
                "{} spray point(s) are not used by the hydraulic model",
                sprinkler.points.len()
            ),
        );
        self.unmapped(
            "ItDbSprinkler",
            "intArray",
            format!(
                "{} integer(s) are not used by the hydraulic model",
                sprinkler.ints.len()
            ),
        );
        self.unmapped(
            "ItDbSprinkler",
            "geometryFields",
            "d188/d190/d198/i1a0/d1a8/d1b0/d1b8/d1c0 and the trailing pair are not mapped",
        );
        self.project.network.emitters.insert(id, emitter);
        self.record_legacy_element(record.handle, id);
    }

    fn add_hydrant(&mut self, record: &SpricadRecord, hydrant: &crate::dwg::SpricadHydrant) {
        let node = self.node_for_symbol(hydrant.curve.p1, record.handle);
        self.handles.insert(record.handle, node);
        let id = self.ids.emitter(format!("{:x}", record.handle));
        let mut emitter = Emitter::new(
            id,
            emitter_number(&hydrant.base),
            EmitterKind::Hydrant,
            node,
        );
        self.apply_sprinkler_base(&mut emitter, &hydrant.base, record.handle);
        emitter.min_flow = Flow::from_l_min(hydrant.flow_l_min.max(0.0));
        emitter.label = hydrant.curve.name.trim().to_string();
        self.project.network.emitters.insert(id, emitter);
        self.record_legacy_element(record.handle, id);
    }

    fn apply_sprinkler_base(
        &mut self,
        emitter: &mut Emitter,
        base: &SpricadSprinklerBase,
        handle: u64,
    ) {
        let k = if base.k_factor_l_min_bar_n.is_finite() && base.k_factor_l_min_bar_n > 0.0 {
            base.k_factor_l_min_bar_n
        } else {
            self.note(
                Severity::Guessed,
                Some(format!("emitter {handle:#x}")),
                "sprinkler-k-default",
                "K factor missing or not positive; default 80 l/min·bar⁰·⁵ used".to_string(),
            );
            80.0
        };
        emitter.k_factor = KFactor::from_l_min_bar(k, 0.5);
        if base.min_pressure_bar.is_finite() && base.min_pressure_bar > 0.0 {
            emitter.min_pressure = Some(Pressure::from_bar(base.min_pressure_bar));
        }
        if base.coverage_area_m2.is_finite() && base.coverage_area_m2 > 0.0 {
            emitter.coverage_area_m2 = Some(base.coverage_area_m2);
        }
        if base.water_application_mm_min.is_finite() && base.water_application_mm_min > 0.0 {
            emitter.density_mm_min = Some(base.water_application_mm_min);
        }
        // The undrawn connection (Anschlussrohr): the report prints its DN and
        // C on the sprinkler row. The payload stores no length; the zero is a
        // real zero-length pipe, so the calculation's auto-fill gives it its
        // physical length (`spri-calc/src/build.rs::arm_over_length_m`).
        emitter.connection = Some(EmitterConnection {
            equivalent_length_m: 0.0,
            nominal_dn: if base.connection_nominal_dn > 0 {
                base.connection_nominal_dn as u32
            } else {
                25
            },
            c_factor: (base.connection_c_value > 0.0).then_some(base.connection_c_value),
            // The newer sprinkler payload stores the connection's DN and C only
            // (`ItDbSprinklerBase`). It has no connection height, so the head
            // sits on the tee's elevation (0) until the user edits it.
            height_m: 0.0,
            elbow_count: 0,
            series: None,
        });
        self.unmapped(
            "ItDbSprinklerBase",
            "connectionHeight",
            "the drawing stores the sprinkler connection's DN and C but no height; \
             imported with height 0 m (head on the tee's elevation)"
                .to_string(),
        );
        if !base.active {
            // Carried to the drawing as the sprinkler stamp's `active = false`
            // (`spri-ocs` drawing import); the model has no active flag.
            self.inactive_emitters.push(emitter.id);
            self.note(
                Severity::Info,
                Some(format!("emitter {handle:#x}")),
                "sprinkler-inactive",
                "sprinkler is marked inactive in the imported drawing".to_string(),
            );
        }
        if base.result_flow_l_min.abs() > 0.0 || base.result_flow_time_min.abs() > 0.0 {
            self.unmapped(
                "ItDbSprinklerBase",
                "storedResults",
                "stored sprinkler results are not imported",
            );
        }
    }

    fn add_fitting(&mut self, record: &SpricadRecord, fitting: &SpricadFitting) {
        let node = self.node_for_symbol(fitting.curve.p1, record.handle);
        self.handles.insert(record.handle, node);
        let id = self.ids.valve(format!("{:x}", record.handle));
        let kind = fitting
            .valve_type
            .and_then(valve_kind_from_symbol)
            .unwrap_or(ValveKind::Gate);
        let mut valve = Valve::new(id, format!("A{:#x}", record.handle), kind);
        valve.from = Some(node);
        valve.label = fitting.curve.name.trim().to_string();
        self.project.network.valves.insert(id, valve);
        self.record_legacy_element(record.handle, id);
        match fitting.valve_type {
            Some(code) if valve_kind_from_symbol(code).is_some() => self.note(
                Severity::Info,
                Some(format!("fitting {:#x}", record.handle)),
                "valve-kind-decoded",
                format!("VENTIL symbol id {code} mapped to {kind:?}"),
            ),
            Some(code) => self.note(
                Severity::Guessed,
                Some(format!("fitting {:#x}", record.handle)),
                "valve-kind-unknown",
                format!("VENTIL symbol id {code} has no valve-kind mapping; using a gate valve"),
            ),
            None => self.note(
                Severity::Guessed,
                Some(format!("fitting {:#x}", record.handle)),
                "fitting-kind-guessed",
                "ItDbFitting carries no valve kind; mapped to a gate valve (Schieber)".to_string(),
            ),
        }
        self.unmapped(
            "ItDbFitting",
            "blockRef/unnamedFields",
            format!(
                "blockRef {:#x}, unnamed_110 {}, count {}, flag {}, unnamed_120 {} not mapped",
                fitting.block_ref,
                fitting.unnamed_110,
                fitting.count,
                fitting.flag_11c,
                fitting.unnamed_120
            ),
        );
    }

    fn add_pump(&mut self, record: &SpricadRecord, pump: &crate::dwg::SpricadPump) {
        let node = self.node_for_symbol(pump.curve.p1, record.handle);
        self.handles.insert(record.handle, node);
        // The 2012 drawings store two pump groups at the same insertion point
        // (duplicate symbol records). One pump at one node is enough; a second
        // one would detach the same downstream pipe.
        if self
            .project
            .network
            .pumps
            .values()
            .any(|existing| existing.node == Some(node))
        {
            self.note(
                Severity::Info,
                Some(format!("pump {:#x}", record.handle)),
                "duplicate-pump-skipped",
                "another pump symbol already sits on this node; duplicate skipped".to_string(),
            );
            return;
        }
        let id = self.ids.pump(format!("{:x}", record.handle));
        let mut model = Pump::new(id, format!("P{:#x}", record.handle));
        model.node = Some(node);
        model.label = if pump.name.trim().is_empty() {
            pump.curve.name.trim().to_string()
        } else {
            pump.name.clone()
        };
        if model.label.is_empty() && record.class.starts_with("IDAT0792") {
            // The legacy type-61 payload names the placeholder "PERT"; keep
            // it so the drawing writer can skip the fake pump symbol.
            model.label = "PERT".to_string();
        }
        if !model.label.is_empty() {
            model.catalog_ref = Some(model.label.clone());
        }
        self.project.network.pumps.insert(id, model);
        self.record_legacy_element(record.handle, id);
        self.unmapped(
            "ItDbPump",
            "curve/reference",
            format!(
                "pump curve is not stored in ItDbPump (reference handle {:#x}); \
                 curve imported empty",
                pump.reference
            ),
        );
        self.unmapped(
            "ItDbPump",
            "unnamedFields",
            format!(
                "unnamed_110 {}, unnamed_120 {} not mapped",
                pump.unnamed_110, pump.unnamed_120
            ),
        );
    }

    /// Remove branch stubs that end in nothing.
    ///
    /// Drawings can carry a pipe that extends past the last sprinkler (one
    /// demo has three 1 m stubs). The plugin's topology check rejects an open
    /// pipe end, and the stub carries no hydraulic demand, so it is trimmed
    /// here and reported instead of breaking the calculation.
    /// The 2012 `IDAT0792` payload is a fixed-layout struct image; only the
    /// validated offsets are mapped. Say so once per type instead of dropping
    /// the remaining bytes silently.
    fn report_legacy_payloads(&mut self, records: &[SpricadRecord]) {
        for record in records {
            if record.class.starts_with("IDAT0792") {
                let type_code = record.class.clone();
                if self.unmapped.insert(("IDAT0792", "partialPayload")) {
                    self.note(
                        Severity::Unmapped,
                        Some(type_code),
                        "legacy-payload-partial",
                        "legacy POLYDATA payload mapped at the validated fixed offsets only; \
                         DN and the remaining bytes are not decoded"
                            .to_string(),
                    );
                }
            }
        }
    }

    fn trim_dead_ends(&mut self) {
        let mut degree: BTreeMap<spri_model::NodeId, usize> = BTreeMap::new();
        for pipe in self.project.network.pipes.values() {
            *degree.entry(pipe.from).or_default() += 1;
            *degree.entry(pipe.to).or_default() += 1;
        }
        let mut symbol_nodes: BTreeSet<spri_model::NodeId> = BTreeSet::new();
        for emitter in self.project.network.emitters.values() {
            symbol_nodes.insert(emitter.node);
        }
        for valve in self.project.network.valves.values() {
            symbol_nodes.extend(valve.from);
            symbol_nodes.extend(valve.to);
        }
        for pump in self.project.network.pumps.values() {
            symbol_nodes.extend(pump.node);
        }
        for supply in self.project.network.supplies.values() {
            symbol_nodes.insert(supply.node);
        }
        // One pass over the source degree map: trim only a leaf pipe, never
        // cascade through a corner (removing one leaf would otherwise make the
        // next through-node look like a leaf and eat the whole branch).
        let dead_ends: BTreeSet<spri_model::NodeId> = degree
            .iter()
            .filter(|(node, count)| **count == 1 && !symbol_nodes.contains(node))
            .map(|(node, _)| *node)
            .collect();
        let remove: Vec<spri_model::PipeId> = self
            .project
            .network
            .pipes
            .iter()
            .filter(|(_, pipe)| dead_ends.contains(&pipe.from) || dead_ends.contains(&pipe.to))
            .map(|(id, _)| *id)
            .collect();
        let mut trimmed_count = 0usize;
        let mut trimmed_length = 0.0f64;
        for id in remove {
            if let Some(pipe) = self.project.network.pipes.remove(&id) {
                trimmed_count += 1;
                trimmed_length += pipe.length.m();
            }
        }
        // Drop the nodes that only existed for a trimmed stub.
        let mut remaining_degree: BTreeMap<spri_model::NodeId, usize> = BTreeMap::new();
        for pipe in self.project.network.pipes.values() {
            *remaining_degree.entry(pipe.from).or_default() += 1;
            *remaining_degree.entry(pipe.to).or_default() += 1;
        }
        let orphaned: Vec<spri_model::NodeId> = self
            .project
            .network
            .nodes
            .keys()
            .filter(|id| !remaining_degree.contains_key(id))
            .copied()
            .collect();
        for id in orphaned {
            self.project.network.nodes.remove(&id);
        }
        if trimmed_count > 0 {
            self.project.legacy.insert(
                "dwg.import.trimmedDeadEnds".to_string(),
                serde_json::json!({
                    "count": trimmed_count,
                    "lengthM": trimmed_length,
                }),
            );
            self.note(
                Severity::Info,
                Some("ItDbPipe".to_string()),
                "dead-end-pipe-trimmed",
                format!(
                    "trimmed {trimmed_count} open pipe end(s) without a symbol ({trimmed_length:.2} m); \
                     they would fail the topology check"
                ),
            );
        }
    }

    fn finish_areas(&mut self) {
        let Some(data) = self.project_data.clone() else {
            return;
        };
        if data.version == 0 {
            // Legacy AC1015: the active area's density/area are in the
            // project payload, but the design-area polygon/membership is not
            // decoded. Keep the figures in the header and let the calculation
            // use every imported sprinkler (as the program does for one
            // area).
            self.project.header.design_density_mm_min =
                data.protection_columns[0].water_application_mm_min;
            self.project.header.design_area_m2 = data.protection_columns[0].design_area_m2;
            self.note(
                Severity::Guessed,
                Some("ItDbProjectData".to_string()),
                "legacy-design-area-membership",
                "design-area density/area imported; membership not stored in the legacy payload,                  all sprinklers are used"
                    .to_string(),
            );
            return;
        }
        let mut areas: Vec<DesignArea> = Vec::new();
        for (index, column) in data.protection_columns.iter().enumerate() {
            let has_data = column.design_area_m2 > 0.0
                || column.water_application_mm_min > 0.0
                || column.sprinkler_count > 0
                || column.max_protection_area_m2 > 0.0
                || column.max_spacing_m > 0.0;
            if !has_data {
                continue;
            }
            let number = if index == 0 {
                data.design_area_number.max(1).to_string()
            } else {
                format!("R{index}")
            };
            let id = self.ids.design_area(&number);
            let mut area = DesignArea::new(
                id,
                number.clone(),
                column.water_application_mm_min,
                column.design_area_m2,
            );
            area.label = ProtectionColumn::ALL[index].label().to_string();
            area.storage_height_m = column.storage_height_m;
            area.max_protection_area_m2 = column.max_protection_area_m2;
            area.sprinkler_count = column.sprinkler_count;
            area.additional_sprinkler_count = column.additional_sprinkler_count;
            area.hydraulic_sprinkler_count = column.hydraulic_sprinkler_count;
            area.floor_count = column.floor_count;
            area.max_spacing_m = column.max_spacing_m;
            area.column = ProtectionColumn::ALL[index];
            if index == 0 {
                for (emitter, area_number) in &self.emitter_area {
                    if *area_number == data.design_area_number.max(1) {
                        area.members.push(*emitter);
                    }
                }
                self.project.header.design_density_mm_min = area.target_density_mm_min;
                self.project.header.design_area_m2 = area.area_m2;
            }
            areas.push(area);
        }
        if areas.is_empty() && data.design_area_number > 0 {
            // No matrix values: still expose the active area number.
            self.note(
                Severity::Info,
                Some("ItDbProjectData".to_string()),
                "design-area-number-only",
                format!(
                    "active design area {} has no density/area values",
                    data.design_area_number
                ),
            );
        }
        // Assign design-area membership on the emitters.
        for (emitter_id, number) in &self.emitter_area {
            let target = if *number == data.design_area_number.max(1) {
                areas.first().map(|area| area.id)
            } else {
                None
            };
            if let Some(emitter) = self.project.network.emitters.get_mut(emitter_id) {
                emitter.design_area = target;
            }
        }
        self.project.design_areas = areas;
        if !data.floors.is_empty() {
            self.note(
                Severity::Info,
                Some("ItDbProjectData".to_string()),
                "floors-stored",
                format!(
                    "{} floor(s) kept in Project::legacy; node elevations come from the pipe geometry",
                    data.floors.len()
                ),
            );
        }
    }

    fn finish_supply(&mut self) {
        let Some(data) = self.project_data.clone() else {
            return;
        };
        let pump_node = self
            .project
            .network
            .pumps
            .values()
            .find_map(|pump| pump.node);
        if data.pressure_at_pump_bar.is_finite() && data.pressure_at_pump_bar > 0.0 {
            let node = pump_node.or_else(|| self.project.network.nodes.keys().next().copied());
            if let Some(node) = node {
                let id = self.ids.supply("e0");
                let mut supply = Supply::new(id, "E0", node);
                supply.kind =
                    SupplyKind::FixedPressure(Pressure::from_bar(data.pressure_at_pump_bar));
                supply.label = format!("pump {:.2} bar", data.pressure_at_pump_bar);
                self.project.network.supplies.insert(id, supply);
            } else {
                self.note(
                    Severity::Unmapped,
                    Some("ItDbProjectData".to_string()),
                    "supply-without-node",
                    "pump pressure present but the drawing has no node".to_string(),
                );
            }
        } else if self
            .project_data
            .as_ref()
            .is_some_and(|data| data.version == 0)
        {
            // The legacy AC1015 drawing stores no supply pressure (the pump is
            // chosen at calculation time). Create the feed-in at the pump node
            // but mark it **not set**: a 0 bar placeholder is not a supply the
            // user entered, and the calculation reports the missing supply
            // instead of solving against an invented 0 bar.
            let node = pump_node.or_else(|| self.project.network.nodes.keys().next().copied());
            if let Some(node) = node {
                let id = self.ids.supply("legacy-feed-in");
                let mut supply = Supply::new(id, "E0", node);
                supply.kind = SupplyKind::FixedPressure(Pressure::zero());
                supply.defined = false;
                supply.label = "legacy feed-in (no stored pressure)".to_string();
                self.project.network.supplies.insert(id, supply);
                self.note(
                    Severity::Guessed,
                    Some("ItDbProjectData".to_string()),
                    "legacy-supply-not-set",
                    "the 2012 drawing stores no supply pressure/pump curve; \
                     the feed-in is marked not set (enter the supply before calculating)"
                        .to_string(),
                );
            }
        } else {
            self.note(
                Severity::Info,
                Some("ItDbProjectData".to_string()),
                "no-supply-pressure",
                "druckAnPumpe is 0; no supply created".to_string(),
            );
        }
        if data.pump_handle != 0 && !self.handles.contains_key(&data.pump_handle) {
            self.note(
                Severity::Info,
                Some("ItDbProjectData".to_string()),
                "pump-handle-unresolved",
                format!(
                    "pump handle {:#x} is not one of the decoded objects",
                    data.pump_handle
                ),
            );
        }
        // Pump curves are catalog references, not wire points; keep the
        // catalog index for the user.
        if data.pump_curve_index > 0 {
            self.project.legacy.insert(
                "dwg.project.pumpCurveIndex".to_string(),
                serde_json::json!(data.pump_curve_index),
            );
        }
    }

    /// Apply the stored legacy elevation profile.
    ///
    /// The drawn LINE fixes the graph; the stored length times the stored unit
    /// direction is the true 3D geometry. Start at the supply node's drawn
    /// elevation and propagate those `Δz` values. Nodes the profile does not
    /// reach keep their drawn elevation.
    fn apply_stored_elevations(&mut self) {
        if self.elevation_constraints.is_empty() {
            return;
        }
        let Some(anchor) = self
            .project
            .network
            .supplies
            .values()
            .next()
            .map(|supply| supply.node)
        else {
            return;
        };
        let Some(anchor_node) = self.project.network.nodes.get(&anchor) else {
            return;
        };
        let anchor_z = anchor_node.elevation.m();
        let mut neighbours: BTreeMap<spri_model::NodeId, Vec<(spri_model::NodeId, f64)>> =
            BTreeMap::new();
        for &(start, end, dz) in &self.elevation_constraints {
            neighbours.entry(start).or_default().push((end, dz));
            neighbours.entry(end).or_default().push((start, -dz));
        }
        let mut elevation: BTreeMap<spri_model::NodeId, f64> = BTreeMap::new();
        elevation.insert(anchor, anchor_z);
        let mut frontier = std::collections::VecDeque::from([anchor]);
        while let Some(node) = frontier.pop_front() {
            let z = elevation[&node];
            for &(next, dz) in neighbours.get(&node).into_iter().flatten() {
                if let std::collections::btree_map::Entry::Vacant(entry) = elevation.entry(next) {
                    entry.insert(z + dz);
                    frontier.push_back(next);
                }
            }
        }
        for (id, z) in elevation {
            if let Some(node) = self.project.network.nodes.get_mut(&id) {
                node.elevation = Length::from_m(z);
            }
        }
    }

    fn finish_legacy(&mut self) {
        self.project.legacy.insert(
            "dwg.import.source".to_string(),
            serde_json::json!("DWG drawing objects"),
        );
        if !self.inactive_emitters.is_empty() {
            self.project.legacy.insert(
                INACTIVE_EMITTERS_KEY.to_string(),
                serde_json::json!(self.inactive_emitters),
            );
        }
        // Keep every verbatim `POLYDATA` payload and its model element(s), so
        // `dwg::encode` can write the source bytes back.
        let sources: Vec<serde_json::Value> = self
            .legacy_sources
            .values()
            .filter(|source| !source.elements.is_empty() && !source.payload.is_empty())
            .map(|source| {
                serde_json::json!({
                    "type": source.type_code,
                    "objectId": source.object_id,
                    "flag": source.flag,
                    "layer": source.layer,
                    "payload": hex(&source.payload),
                    "elements": source.elements,
                })
            })
            .collect();
        if !sources.is_empty() {
            self.project
                .legacy
                .insert("dwg.legacy.records".to_string(), serde_json::json!(sources));
        }
    }
}

// ---------------------------------------------------------------------------
// Small helpers
// ---------------------------------------------------------------------------

/// Lower-case hex of a byte slice (`Project::legacy` payload retention).
fn hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(text, "{byte:02x}");
    }
    text
}

/// Merge key of a drawing point (0.1 mm).
fn node_key(point: Point3) -> String {
    format!(
        "{:.*},{:.*},{:.*}",
        NODE_KEY_DECIMALS,
        normalized_zero(point[0]),
        NODE_KEY_DECIMALS,
        normalized_zero(point[1]),
        NODE_KEY_DECIMALS,
        normalized_zero(point[2])
    )
}

/// Normalise `-0.0` so the node key does not split it from `0.0`.
fn normalized_zero(value: f64) -> f64 {
    if value == 0.0 {
        0.0
    } else {
        value
    }
}

/// End point of a pipe: `p1 + laenge × p2`.
pub fn pipe_end(pipe: &SpricadPipe) -> Point3 {
    let length = pipe.base.length_m;
    if length.is_finite() && length >= 0.0 {
        [
            pipe.curve.p1[0] + length * pipe.curve.p2[0],
            pipe.curve.p1[1] + length * pipe.curve.p2[1],
            pipe.curve.p1[2] + length * pipe.curve.p2[2],
        ]
    } else {
        pipe.curve.p1
    }
}

/// Parameter `t ∈ [0, 1]` and distance of `point` from the segment `a → b`.
fn segment_parameter(a: Point3, b: Point3, point: Point3) -> Option<(f64, f64)> {
    let dx = b[0] - a[0];
    let dy = b[1] - a[1];
    let dz = b[2] - a[2];
    let denominator = dx * dx + dy * dy + dz * dz;
    if denominator <= 1e-18 {
        return None;
    }
    let px = point[0] - a[0];
    let py = point[1] - a[1];
    let pz = point[2] - a[2];
    let t = (px * dx + py * dy + pz * dz) / denominator;
    if !(-1e-9..=1.0 + 1e-9).contains(&t) {
        return None;
    }
    let closest = [a[0] + t * dx, a[1] + t * dy, a[2] + t * dz];
    Some((t.clamp(0.0, 1.0), geometric_length(closest, point)))
}

fn geometric_length(a: Point3, b: Point3) -> f64 {
    let dx = b[0] - a[0];
    let dy = b[1] - a[1];
    let dz = b[2] - a[2];
    (dx * dx + dy * dy + dz * dz).sqrt()
}

/// Catalog variant whose inner diameters match the legacy table ID 1
/// (`DIN EN 10220 (>incl. DN32) / 10255 (<incl. DN25) welded, C120`).
///
/// Only an inner-diameter lookup: the id is **not** stored on the pipe, so the
/// project's AEQUIVAL table stays authoritative for fitting prices.
fn legacy_series(dn: i32) -> &'static str {
    if dn >= 32 {
        "en10217"
    } else {
        "en10255"
    }
}

/// Valve kind for a legacy `VENTIL` symbol id (the `Typ`/symbol id in the
/// payload).
///
/// `None` = a symbol with no valve column (strainer, foot valve, foam, …);
/// callers keep the gate placeholder and report the unmapped code. The drawing
/// encoder uses the same map to decide whether the stored symbol still means
/// the model's kind.
pub fn valve_kind_from_symbol(code: i32) -> Option<ValveKind> {
    match code {
        7 | 8 => Some(ValveKind::WetAlarm),
        9 | 10 => Some(ValveKind::DryAlarm),
        11 | 12 | 21 => Some(ValveKind::Gate),
        13 => Some(ValveKind::Butterfly),
        14 => Some(ValveKind::Check),
        _ => None,
    }
}

fn pipe_number(pipe: &SpricadPipe) -> String {
    let number = pipe.base.number;
    if number > 0 {
        format!("R{number}")
    } else if !pipe.curve.name.trim().is_empty() {
        pipe.curve.name.trim().to_string()
    } else {
        "R".to_string()
    }
}

fn emitter_number(base: &SpricadSprinklerBase) -> String {
    if base.number > 0 {
        format!("S{}", base.number)
    } else {
        "S".to_string()
    }
}

#[cfg(test)]
mod tests;
