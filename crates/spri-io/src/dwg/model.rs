//! Typed values decoded from the drawing's DWG custom objects (`ItDb*`).
//!
//! Field names follow the DWG `dwgInFields` layout. Units are those of the DWG
//! stream: lengths in metres, pressures in bar, flows in l/min unless the name
//! says otherwise. The importer (`crate::import::dwg`) converts them to SI.

/// A point or vector in drawing metres.
pub type Point3 = [f64; 3];

/// One `ItAnnotationComp` element inside an [`SpricadCurve`].
///
/// Only the identity and the (usually empty) array counts are kept: the
/// annotation geometry is not needed for the hydraulic model, but it is part
/// of the record and must not stop the decode.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SpricadAnnotationComponent {
    /// Wire version of the embedded `ItImpObj` base.
    pub impobj_version: i16,
    /// Component version.
    pub version: i16,
    /// Handle-like component id.
    pub id: u64,
    /// Number of stored point pairs.
    pub offset_pairs: usize,
}

/// Common `ItDbCurve` base of every drawing entity.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SpricadCurve {
    /// Curve version (gate `<2`).
    pub version: i16,
    /// Start point `p1`.
    pub p1: Point3,
    /// Second point / direction `p2`.
    ///
    /// For pipes this is the **unit direction**; the end point is
    /// `p1 + length × p2`.
    pub p2: Point3,
    /// Extrusion direction / normal `p3`.
    pub p3: Point3,
    /// Integer (wire: BLL, measured `0`).
    pub x1: u64,
    /// Double (measured `0.0`).
    pub x2: f64,
    /// Name string (text stream).
    pub name: String,
    /// Raw byte (measured `0x40`).
    pub x3: u8,
    /// Bool.
    pub b1: bool,
    /// Bool.
    pub b2: bool,
    /// Embedded annotation components, in stream order.
    pub components: Vec<SpricadAnnotationComponent>,
}

/// `ItDbPipeBase` fields (`ItDbPipe` and `ItDbBranchPipe` share them).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SpricadPipeBase {
    /// Unnamed double (measured `4.0`).
    pub unnamed_118_m: f64,
    /// Geometric length (`laenge`) in metres.
    pub length_m: f64,
    /// Extra equivalent length (`zusatzLaenge`) in metres.
    pub extra_length_m: f64,
    /// Nominal diameter (`dNWert`) in millimetres.
    pub dn_mm: f64,
    /// Roughness C-value (`cWert`), e.g. 120 for Hazen–Williams.
    pub c_value: f64,
    /// Number assigned automatically (`nummerAutomatisch`).
    pub number_automatic: bool,
    /// Pipe number (`nummer`).
    pub number: i32,
    /// Sub-number (`unterNummer`).
    pub sub_number: i32,
    /// Completion/series number (`fertigNr`).
    pub completion_number: i32,
    /// Fitting at the start (`formstueckStart`).
    pub fitting_start: i32,
    /// Fitting at the end (`formstueckEnd`).
    pub fitting_end: i32,
    /// Node number at the start (`knotennummerStart`), `-1` = none.
    pub node_start: i32,
    /// Node number at the end (`knotennummerEnd`), `-1` = none.
    pub node_end: i32,
    /// Stored result water flow (`ergebnisWasser`) in l/min.
    pub result_flow_l_min: f64,
    /// Stored result pressure loss (`ergebnisDruckverlust`) in bar.
    pub result_pressure_loss_bar: f64,
    /// Stored result velocity (`ergebnisGeschwindigkeit`) in m/s.
    pub result_velocity_m_s: f64,
    /// Stored flow-time start (`ergebnisFliesszeitStart`) in minutes.
    pub result_flow_time_start_min: f64,
    /// Stored flow-time end (`ergebnisFliesszeitEnd`) in minutes.
    pub result_flow_time_end_min: f64,
    /// Pipe type code (`typ`) as streamed after the results.
    pub kind_code: i32,
    /// Stored legacy length (`POLYDATA`), when it differs from the drawn
    /// geometry. Kept for the import report; the hydraulic model uses the
    /// drawn geometry so the graph stays connected.
    pub legacy_stored_length_m: Option<f64>,
    /// Conditional trailing double (absent in newer demo files).
    pub unnamed_188: Option<f64>,
    /// Conditional trailing double (absent in newer demo files).
    pub unnamed_190: Option<f64>,
}

/// A decoded pipe (`ItDbPipe`) or branch pipe (`ItDbBranchPipe`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SpricadPipe {
    /// Common curve base.
    pub curve: SpricadCurve,
    /// Pipe fields.
    pub base: SpricadPipeBase,
    /// `true` for `ItDbBranchPipe` (`Strangrohr`), `false` for `ItDbPipe` (`Rohr`).
    pub is_branch: bool,
}

/// `ItDbSprinklerBase` fields (`ItDbSprinkler` and `ItDbHydrant` share them).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SpricadSprinklerBase {
    /// Discharge coefficient K in l/min·bar⁻ⁿ.
    pub k_factor_l_min_bar_n: f64,
    /// Water application rate (`wasserbeaufschlagung`) in mm/min.
    pub water_application_mm_min: f64,
    /// Coverage area (`schutzflaeche`) in m².
    pub coverage_area_m2: f64,
    /// Sprinkler number (`nummer`).
    pub number: i32,
    /// Design-area number (`wirkflaechenNummer`).
    pub design_area_number: i32,
    /// Active in the calculation (`aktiviert`).
    pub active: bool,
    /// Minimum operating pressure (`mindestdruck`) in bar.
    pub min_pressure_bar: f64,
    /// Stored result discharge rate (`ergebnisAusflussrate`) in l/min.
    pub result_flow_l_min: f64,
    /// Stored result flow time (`ergebnisFliesszeit`) in minutes.
    pub result_flow_time_min: f64,
    /// Nominal diameter of the undrawn sprinkler connection (Anschlussrohr),
    /// mm — the `SPRINKLER` payload f64 after the flag byte (`0` = not
    /// stored).
    ///
    /// The pressure-loss table prints it on the sprinkler row together with
    /// the connection's C value, which is the "Supply pipe / Sprinkler
    /// connection: DN value, C value" dialog.
    pub connection_nominal_dn: i32,
    /// Hazen-Williams C of the undrawn sprinkler connection (`0` = not stored;
    /// 120 in the known drawings, printed next to the DN).
    pub connection_c_value: f64,
}

/// A decoded sprinkler (`ItDbSprinkler`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SpricadSprinkler {
    /// Common curve base (position in `curve.p1`).
    pub curve: SpricadCurve,
    /// Sprinkler base fields.
    pub base: SpricadSprinklerBase,
    /// Spray points (`AcArray<AcGePoint3d>`).
    pub points: Vec<Point3>,
    /// Integer array (`AcArray<int>`), measured `[-1]`.
    pub ints: Vec<i32>,
    /// Bool.
    pub flag_180: bool,
    /// Double (measured `20`).
    pub d188: f64,
    /// Double (measured `120`).
    pub d190: f64,
    /// Double (measured `0`).
    pub d198: f64,
    /// Integer (measured `1`).
    pub i1a0: i32,
    /// Double (measured `2`).
    pub d1a8: f64,
    /// Double.
    pub d1b0: f64,
    /// Double.
    pub d1b8: f64,
    /// Double.
    pub d1c0: f64,
    /// Conditional trailing double.
    pub d1c8: Option<f64>,
    /// Conditional trailing double.
    pub d1d0: Option<f64>,
}

/// A decoded hydrant (`ItDbHydrant`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SpricadHydrant {
    /// Common curve base.
    pub curve: SpricadCurve,
    /// Sprinkler-style base fields.
    pub base: SpricadSprinklerBase,
    /// Hydrant flow in l/min.
    pub flow_l_min: f64,
}

/// A decoded fitting / valve symbol (`ItDbFitting`, DXF `Armatur`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SpricadFitting {
    /// Common curve base.
    pub curve: SpricadCurve,
    /// Valve symbol id (`VENTIL` payload, legacy `Typ`, 4/5 swapped by
    /// `Read`). `None` for an `ItDbFitting` (2018 format): 7/8 wet alarm,
    /// 9/10 dry alarm, 11/12 gate, 13 butterfly, 14 non-return.
    pub valve_type: Option<i32>,
    /// Unnamed double.
    pub unnamed_110: f64,
    /// Count.
    pub count: i32,
    /// Flag.
    pub flag_11c: bool,
    /// Integer at the field after the flag.
    pub unnamed_120: i32,
    /// Block reference (handle stream).
    pub block_ref: u64,
}

/// A decoded pump symbol (`ItDbPump`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SpricadPump {
    /// Common curve base.
    pub curve: SpricadCurve,
    /// Integer.
    pub unnamed_110: i32,
    /// Name string.
    pub name: String,
    /// Integer at the field after the name.
    pub unnamed_120: i32,
    /// Catalog/curve reference (handle stream).
    pub reference: u64,
}

/// One of the five protection columns (`Deckenschutz`, `Regalschutz1..4`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SpricadProtectionColumn {
    /// Storage height in metres.
    pub storage_height_m: f64,
    /// Water application rate in mm/min.
    pub water_application_mm_min: f64,
    /// Design area in m².
    pub design_area_m2: f64,
    /// Maximum protection area per sprinkler in m².
    pub max_protection_area_m2: f64,
    /// Sprinklers in the design area.
    pub sprinkler_count: i32,
    /// Additional sprinklers.
    pub additional_sprinkler_count: i32,
    /// Sprinklers considered hydraulically.
    pub hydraulic_sprinkler_count: i32,
    /// Floor levels covered.
    pub floor_count: i32,
    /// Maximum sprinkler spacing in metres.
    pub max_spacing_m: f64,
}

/// Version stamp (`ItVersion`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SpricadVersion {
    /// Wire version (gate `<3`).
    pub version: i16,
    /// Major part.
    pub major: i32,
    /// Legacy part, present only when `version < 2`.
    pub legacy: Option<i32>,
    /// Build part.
    pub build: i32,
}

/// Labelling flags (`ItBeschriftung`, embedded three times).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SpricadLabelFlags {
    /// Wire version (gate `<2`).
    pub version: i16,
    /// Seven label flags (`b0..b6`).
    pub flags: [bool; 7],
}

/// One floor (`ItFloor`) of the embedded floor array.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SpricadFloor {
    /// Embedded `ItImpObj` version.
    pub impobj_version: i16,
    /// Floor version.
    pub version: i16,
    /// Id.
    pub id: u64,
    /// First name string.
    pub name1: String,
    /// Second name string.
    pub name2: String,
    /// Referenced object handles.
    pub references: Vec<u64>,
}

/// Project data (`ItDbProjectData`, one per drawing, NOD subtree).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SpricadProjectData {
    /// Wire version (gate `<2`).
    pub version: i16,
    /// Project number (`projektnummer`, read twice on the wire).
    pub project_number: String,
    /// Operator line 1 (`bauvorhaben1`, Betreiber1).
    pub operator1: String,
    /// Operator line 2 (`bauvorhaben2`, Betreiber2).
    pub operator2: String,
    /// Operator line 3 (`bauvorhaben3`, Betreiber3).
    pub operator3: String,
    /// Object (`objekt`).
    pub object: String,
    /// Building (`gebaeude`).
    pub building: String,
    /// Date as stored (`datum`).
    pub date: String,
    /// Clerk (`sachbearbeiter`).
    pub clerk: String,
    /// Hazard (`brandgefahr`).
    pub hazard: String,
    /// Storage type (`lagergut`, Lagerart).
    pub storage_type: String,
    /// Roughness as text (`rohrrauigkeit`, a string in this class).
    pub roughness_text: String,
    /// Pipe standard (`rohreNachDIN`, a string here).
    pub pipe_standard: String,
    /// Hydrant water quantity as text (`wassermengeFuerHydrant`).
    pub hydrant_water_text: String,
    /// Deluge system designation (`spruehWasserBezeichnung`).
    pub deluge_description: String,
    /// Deluge system size (`spruehWasserGroesse`).
    pub deluge_size: String,
    /// Unnamed strings `0x90..0xb0`.
    pub unnamed_strings: [String; 5],
    /// Hydrant pipe number (`rohrNrHydrant`).
    pub hydrant_pipe_number: i32,
    /// Hydrant sprinkler number (`sprinklerNrHydrant`).
    pub hydrant_sprinkler_number: i32,
    /// Active design-area number (`nrWirkflaeche`).
    pub design_area_number: i32,
    /// Results table start page.
    pub results_start_page: i32,
    /// Pipe list start page.
    pub pipe_list_start_page: i32,
    /// Conversion table id (`DurchmTab`).
    pub conversion_table_id: i32,
    /// Pump curve list index (`pumpenKennlinie`).
    pub pump_curve_index: i32,
    /// Fluid density (`fluidDichte`).
    pub fluid_density: f64,
    /// Kinematic viscosity (`viskositaet`).
    pub viscosity: f64,
    /// Pump-curve limit (`grenzwertPumpenKennlinie`).
    pub pump_curve_limit: f64,
    /// Foam system flag (`schaumLoeschAnlage`).
    pub foam_system: bool,
    /// Calculate the pump curve (`calcPumpenKennlinie`).
    pub calculate_pump_curve: bool,
    /// System type (`anlagenart`).
    pub system_type: i32,
    /// Units (`einheit`, 6 = metres).
    pub units: i32,
    /// Active area favourability (`wirkflaeche`, 0 = most favourable).
    pub area_favourability: i32,
    /// Unnamed int.
    pub unnamed_108: i32,
    /// Protection columns: `Deckenschutz`, `Regalschutz1..4`.
    pub protection_columns: [SpricadProtectionColumn; 5],
    /// Calculation method (`berechnungsart`).
    pub calculation_method: i32,
    /// Pump object handle (`pumpe`).
    pub pump_handle: u64,
    /// Pressure at the pump (`druckAnPumpe`) in bar.
    pub pressure_at_pump_bar: f64,
    /// Key sprinkler handle.
    pub key_sprinkler_handle: u64,
    /// Sprinkler flow-time handle.
    pub sprinkler_flow_time_handle: u64,
    /// Valve flow-time handle.
    pub valve_flow_time_handle: u64,
    /// Label flags for pipes.
    pub labels_pipe: SpricadLabelFlags,
    /// Label flags for branch pipes.
    pub labels_branch: SpricadLabelFlags,
    /// Label flags for sprinklers.
    pub labels_sprinkler: SpricadLabelFlags,
    /// Result limits: min/max flow (l/min), min/max pressure loss (bar),
    /// min/max velocity (m/s).
    pub result_limits: [f64; 6],
    /// Worst sprinkler handle.
    pub worst_sprinkler_handle: u64,
    /// Data version (`ItVersion`).
    pub data_version: SpricadVersion,
    /// Original data version (`ItVersion`).
    pub original_data_version: SpricadVersion,
    /// Handle seed (`handseed`, BLL).
    pub handle_seed: u64,
    /// Project GUID (16 raw bytes).
    pub guid: [u8; 16],
    /// Floors stored in the embedded `ItImpArray`.
    pub floors: Vec<SpricadFloor>,
    /// Grid definition string (read last).
    pub grid_definition: String,
}

/// A decoded drawing object.
#[derive(Debug, Clone, PartialEq)]
pub enum SpricadObject {
    /// `ItDbPipe` (`Rohr`).
    Pipe(SpricadPipe),
    /// `ItDbBranchPipe` (`Strangrohr`).
    BranchPipe(SpricadPipe),
    /// `ItDbSprinkler` (`Sprinkler`).
    Sprinkler(SpricadSprinkler),
    /// `ItDbHydrant`.
    Hydrant(SpricadHydrant),
    /// `ItDbFitting` (`Armatur`).
    Fitting(SpricadFitting),
    /// `ItDbPump` (`Pumpe`).
    Pump(SpricadPump),
    /// `ItDbProjectData`.
    ProjectData(Box<SpricadProjectData>),
}

/// One decoded record together with its identity from the DWG.
#[derive(Debug, Clone, PartialEq)]
pub struct SpricadRecord {
    /// DWG handle of the object.
    pub handle: u64,
    /// Owner handle (0 for entities read from the entity section).
    pub owner: u64,
    /// Layer name (entities only; empty for objects).
    pub layer: String,
    /// DXF class name as stored in the drawing (`Rohr`, `Sprinkler`, …).
    pub class: String,
    /// Normalised C++ class name used by the decoder (`ItDbPipe`, …).
    pub cpp_class: String,
    /// True for entities, false for objects.
    pub is_entity: bool,
    /// The decoded object.
    pub object: SpricadObject,
    /// Legacy `IDAT0792` type code (`51`…`61`), when this record came from
    /// the 2012 XDATA container.
    pub legacy_type_code: Option<i16>,
    /// Legacy per-drawing object id (`value[1]`).
    pub legacy_object_id: i16,
    /// Legacy flag / node number (`value[2]`).
    pub legacy_flag: i16,
    /// Verbatim `POLYDATA` payload. Kept so the exporter can write back every
    /// byte the decoder does not map.
    pub legacy_payload: Vec<u8>,
}
