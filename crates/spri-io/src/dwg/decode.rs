//! DWG object decoder.
//!
//! The DWG codec keeps the verbatim merged record of every unknown class-based
//! entity/object (`raw_dwg_data`). This module owns the field maps for the
//! drawing classes; callers only supply a [`DwgBits`] view positioned at the
//! first class field (after the entity/object common preamble).
//!
//! The wire layout was validated bit-exactly on the demo objects; the field
//! meanings are documented per class below.

use crate::dwg::error::DwgError;
use crate::dwg::model::*;

/// One decoded field for diagnostics (`tools/dwgdump` prints these).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedField {
    /// Field path, e.g. `pipe.dNWert`.
    pub name: String,
    /// Rendered value (`"80"`, `"(1, 0, 0)"`, `"1a2b/SoftPointer"`).
    pub value: String,
    /// Absolute bit position after the field in the merged record.
    pub bit: i64,
}

/// Result of decoding one class record.
#[derive(Debug, Clone, PartialEq)]
pub struct DecodedRecord {
    /// The typed object.
    pub object: SpricadObject,
    /// Every field, in stream order (for the dump tool and diagnostics).
    pub fields: Vec<DecodedField>,
    /// Values that decoded but look implausible (versions, counts, …).
    pub problems: Vec<String>,
    /// Bits consumed by the class fields.
    pub bits_used: i64,
}

/// The bit-level operations the decoder needs from a DWG merged reader.
///
/// Implemented by the two hosts that own a codec: `spri-ocs` (through
/// `ocs_plugin_api::host::acadrust`) and `tools/dwgdump`. Keeping the codec
/// out of `spri-io` lets both use the *same* field maps and version handling.
pub trait DwgBits {
    /// Read one bit.
    fn read_bit(&mut self) -> bool;
    /// Read one raw byte.
    fn read_byte(&mut self) -> u8;
    /// Read raw bytes.
    fn read_bytes(&mut self, length: usize) -> Vec<u8>;
    /// Read a DWG `BS`.
    fn read_bit_short(&mut self) -> i16;
    /// Read a DWG `BL`.
    fn read_bit_long(&mut self) -> i32;
    /// Read a DWG `BLL`.
    fn read_bit_long_long(&mut self) -> i64;
    /// Read a DWG `BD`.
    fn read_bit_double(&mut self) -> f64;
    /// Read a DWG `3BD`.
    fn read_3bit_double(&mut self) -> Point3;
    /// Read a DWG variable text (`TV`).
    fn read_variable_text(&mut self) -> String;
    /// Read a typed handle reference; returns `(handle, reference type code)`.
    fn read_typed_handle(&mut self) -> (u64, u8);
    /// Current position in the merged record, in bits.
    fn position_in_bits(&self) -> i64;
    /// Bits left in the main (data) stream before the text/handle streams.
    fn main_remaining_bits(&self) -> i64;
    /// The first two bits of the main stream, without consuming them.
    fn peek_2_bits(&self) -> u8;
    /// Check the underlying reader for truncation/corruption.
    fn check_error(&self) -> Result<(), String>;
}

/// Map a BAT/WWG class name to the C++ class name whose field map this module
/// implements.
///
/// The DXF names of the entities are German (`Rohr`, `Strangrohr`,
/// `Sprinkler`, `Armatur`, `Pumpe`) while their C++ names are the `ItDb*`
/// names.
pub fn normalise_class(dxf_name: &str, cpp_name: &str) -> String {
    if cpp_name.starts_with("ItDb") || cpp_name.starts_with("It") {
        return cpp_name.to_string();
    }
    match dxf_name {
        "Rohr" => "ItDbPipe",
        "Strangrohr" => "ItDbBranchPipe",
        "Sprinkler" => "ItDbSprinkler",
        "Armatur" => "ItDbFitting",
        "Pumpe" => "ItDbPump",
        "Hydrant" => "ItDbHydrant",
        "ItDbProjectData" => "ItDbProjectData",
        other => other,
    }
    .to_string()
}

/// True when `class` is a class this decoder handles.
pub fn is_supported(class: &str) -> bool {
    matches!(
        class,
        "ItDbPipe"
            | "ItDbBranchPipe"
            | "ItDbSprinkler"
            | "ItDbHydrant"
            | "ItDbFitting"
            | "ItDbPump"
            | "ItDbProjectData"
    )
}

// ---------------------------------------------------------------------------
// Field reader with diagnostics
// ---------------------------------------------------------------------------

struct Dec<'a, B: DwgBits> {
    bits: &'a mut B,
    start: i64,
    class: String,
    handle: u64,
    fields: Vec<DecodedField>,
    problems: Vec<String>,
}

impl<'a, B: DwgBits> Dec<'a, B> {
    fn new(bits: &'a mut B, class: &str, handle: u64) -> Self {
        Self {
            start: bits.position_in_bits(),
            class: class.to_string(),
            handle,
            bits,
            fields: Vec::new(),
            problems: Vec::new(),
        }
    }

    fn offset(&self) -> i64 {
        self.bits.position_in_bits() - self.start
    }

    fn fail<T>(&self, message: impl Into<String>) -> Result<T, DwgError> {
        Err(DwgError::Decode {
            class: self.class.clone(),
            handle: self.handle,
            bit_offset: self.offset(),
            message: message.into(),
        })
    }

    fn record(&mut self, name: &str, value: String) {
        self.fields.push(DecodedField {
            name: name.to_string(),
            value,
            bit: self.bits.position_in_bits(),
        });
    }

    fn bs(&mut self, name: &str) -> i16 {
        let value = self.bits.read_bit_short();
        self.record(name, value.to_string());
        value
    }

    fn bl(&mut self, name: &str) -> i32 {
        let value = self.bits.read_bit_long();
        self.record(name, value.to_string());
        value
    }

    fn bd(&mut self, name: &str) -> f64 {
        let value = self.bits.read_bit_double();
        self.record(name, value.to_string());
        value
    }

    fn bit(&mut self, name: &str) -> bool {
        let value = self.bits.read_bit();
        self.record(name, value.to_string());
        value
    }

    fn byte(&mut self, name: &str) -> u8 {
        let value = self.bits.read_byte();
        self.record(name, value.to_string());
        value
    }

    fn tv(&mut self, name: &str) -> String {
        let value = self.bits.read_variable_text();
        self.record(name, format!("{value:?}"));
        value
    }

    fn handle(&mut self, name: &str) -> u64 {
        let (value, kind) = self.bits.read_typed_handle();
        self.record(name, format!("{value:#x}/{kind}"));
        value
    }

    fn p3(&mut self, name: &str) -> Point3 {
        let value = self.bits.read_3bit_double();
        self.record(name, format!("({}, {}, {})", value[0], value[1], value[2]));
        value
    }

    fn u64_bll(&mut self, name: &str) -> u64 {
        let value = self.bits.read_bit_long_long();
        self.record(name, format!("{value:#x} (BLL)"));
        value as u64
    }

    fn bytes(&mut self, name: &str, length: usize) -> Vec<u8> {
        let value = self.bits.read_bytes(length);
        self.record(
            name,
            format!(
                "{} bytes: 0x{}",
                value.len(),
                value.iter().map(|b| format!("{b:02x}")).collect::<String>()
            ),
        );
        value
    }

    fn note(&mut self, message: impl Into<String>) {
        self.problems.push(message.into());
    }

    /// Are there `reserve` main bits left after a complete bit double here?
    fn bd_fits(&self, reserve: i64) -> bool {
        let remaining = self.bits.main_remaining_bits();
        if remaining < 2 {
            return false;
        }
        let need = if self.bits.peek_2_bits() == 0 { 66 } else { 2 };
        remaining - need >= reserve
    }

    /// Read a count and reject an implausible value instead of allocating.
    fn count(
        &mut self,
        name: &str,
        min: i32,
        max: i32,
        bits_per_item: i64,
    ) -> Result<i32, DwgError> {
        let value = self.bl(name);
        if value < min || value > max {
            return self.fail(format!("implausible count {value} for {name}"));
        }
        if bits_per_item > 0 && i64::from(value) * bits_per_item > self.bits.main_remaining_bits() {
            return self.fail(format!(
                "count {value} for {name} does not fit in the remaining record"
            ));
        }
        Ok(value)
    }
}

// ---------------------------------------------------------------------------
// Class field maps
// ---------------------------------------------------------------------------

/// `ItAnnotationComp` element fields.
///
/// `[ItImpObj BS][BS][BLL id][2×(BL, N×(3BD,3BD))][2×(BL, N×(3BD,BL))]
/// [3×(BL, N×(3BD,BD))]` — all six arrays are empty in the demo files.
fn annotation_component<B: DwgBits>(
    d: &mut Dec<'_, B>,
    prefix: &str,
) -> Result<SpricadAnnotationComponent, DwgError> {
    let impobj_version = d.bs(&format!("{prefix}.v_impobj"));
    let version = d.bs(&format!("{prefix}.version"));
    if !(0..=1).contains(&impobj_version) || !(0..=1).contains(&version) {
        d.note(format!(
            "{prefix}.version implausible: {impobj_version}/{version}"
        ));
    }
    let id = d.u64_bll(&format!("{prefix}.id"));
    let mut offset_pairs = 0usize;
    for k in 0..2 {
        let n = d.count(&format!("{prefix}.off{k}.n"), 0, 10_000, 48)?;
        offset_pairs += n as usize;
        for i in 0..n {
            d.p3(&format!("{prefix}.off{k}[{i}].a"));
            d.p3(&format!("{prefix}.off{k}[{i}].b"));
        }
    }
    for k in 0..2 {
        let n = d.count(&format!("{prefix}.int{k}.n"), 0, 10_000, 98)?;
        for i in 0..n {
            d.p3(&format!("{prefix}.int{k}[{i}].pt"));
            d.bl(&format!("{prefix}.int{k}[{i}].v"));
        }
    }
    for k in 0..3 {
        let n = d.count(&format!("{prefix}.dbl{k}.n"), 0, 10_000, 66)?;
        for i in 0..n {
            d.p3(&format!("{prefix}.dbl{k}[{i}].pt"));
            d.bd(&format!("{prefix}.dbl{k}[{i}].v"));
        }
    }
    Ok(SpricadAnnotationComponent {
        impobj_version,
        version,
        id,
        offset_pairs,
    })
}

/// `ItDbCurve` base.
fn curve<B: DwgBits>(d: &mut Dec<'_, B>) -> Result<SpricadCurve, DwgError> {
    let version = d.bs("curve.version");
    if !(0..=1).contains(&version) {
        d.note(format!("curve.version implausible: {version}"));
    }
    let p1 = d.p3("curve.p1");
    let p2 = d.p3("curve.p2");
    let p3 = d.p3("curve.p3");
    let x1 = d.u64_bll("curve.x1");
    let x2 = d.bd("curve.x2");
    let name = d.tv("curve.name");
    let x3 = d.byte("curve.x3");
    let b1 = d.bit("curve.b1");
    let b2 = d.bit("curve.b2");
    let sub_version = d.bs("curve.sub.version");
    if !(0..=1).contains(&sub_version) {
        d.note(format!("curve.sub.version implausible: {sub_version}"));
    }
    let count = d.count("curve.sub.count", 0, 1000, 2)?;
    let mut components = Vec::with_capacity(count as usize);
    for i in 0..count {
        d.tv(&format!("curve.sub[{i}].class"));
        components.push(annotation_component(d, &format!("curve.sub[{i}]"))?);
    }
    Ok(SpricadCurve {
        version,
        p1,
        p2,
        p3,
        x1,
        x2,
        name,
        x3,
        b1,
        b2,
        components,
    })
}

/// Read the per-derived-class version short.
fn level_version<B: DwgBits>(d: &mut Dec<'_, B>, name: &str) -> i16 {
    let version = d.bs(name);
    if !(0..=1).contains(&version) {
        d.note(format!("{name} implausible: {version}"));
    }
    version
}

/// `ItDbPipeBase`.
fn pipe_base<B: DwgBits>(d: &mut Dec<'_, B>) -> Result<SpricadPipeBase, DwgError> {
    let mut base = SpricadPipeBase {
        unnamed_118_m: d.bd("pipe.unnamed_118"),
        length_m: d.bd("pipe.laenge"),
        extra_length_m: d.bd("pipe.zusatzLaenge"),
        dn_mm: d.bd("pipe.dNWert"),
        c_value: d.bd("pipe.cWert"),
        number_automatic: d.bit("pipe.nummerAutomatisch"),
        number: d.bl("pipe.nummer"),
        sub_number: d.bl("pipe.unterNummer"),
        completion_number: d.bl("pipe.fertigNr"),
        fitting_start: d.bl("pipe.formstueckStart"),
        fitting_end: d.bl("pipe.formstueckEnd"),
        node_start: d.bl("pipe.knotennummerStart"),
        node_end: d.bl("pipe.knotennummerEnd"),
        result_flow_l_min: d.bd("pipe.ergebnisWasser"),
        result_pressure_loss_bar: d.bd("pipe.ergebnisDruckverlust"),
        result_velocity_m_s: d.bd("pipe.ergebnisGeschwindigkeit"),
        result_flow_time_start_min: d.bd("pipe.ergebnisFliesszeitStart"),
        result_flow_time_end_min: d.bd("pipe.ergebnisFliesszeitEnd"),
        kind_code: d.bl("pipe.typ"),
        ..SpricadPipeBase::default()
    };
    // The trailing doubles are absent from the newer demo records (the record
    // ends with the following class version); read them only when the bits are
    // really there.
    if d.bd_fits(10) {
        base.unnamed_188 = Some(d.bd("pipe.unnamed_188"));
    }
    if d.bd_fits(10) {
        base.unnamed_190 = Some(d.bd("pipe.unnamed_190"));
    }
    Ok(base)
}

/// `ItDbSprinklerBase`.
fn sprinkler_base<B: DwgBits>(d: &mut Dec<'_, B>) -> SpricadSprinklerBase {
    SpricadSprinklerBase {
        k_factor_l_min_bar_n: d.bd("sprinkler.kFaktor"),
        water_application_mm_min: d.bd("sprinkler.wasserbeaufschlagung"),
        coverage_area_m2: d.bd("sprinkler.schutzflaeche"),
        number: d.bl("sprinkler.nummer"),
        design_area_number: d.bl("sprinkler.wirkflaechenNummer"),
        active: d.bit("sprinkler.aktiviert"),
        min_pressure_bar: d.bd("sprinkler.mindestdruck"),
        result_flow_l_min: d.bd("sprinkler.ergebnisAusflussrate"),
        result_flow_time_min: d.bd("sprinkler.ergebnisFliesszeit"),
        // The 2012 block stores the connection elsewhere (the older records
        // carry no value); the legacy `POLYDATA` reader fills these.
        ..SpricadSprinklerBase::default()
    }
}

/// `ItDbSprinkler` own block.
fn sprinkler_block<B: DwgBits>(d: &mut Dec<'_, B>) -> Result<SpricadSprinkler, DwgError> {
    let point_count = d.count("sprinkler.point_count", 0, 10_000, 66)?;
    let mut points = Vec::with_capacity(point_count as usize);
    for i in 0..point_count {
        points.push(d.p3(&format!("sprinkler.point[{i}]")));
    }
    let int_count = d.count("sprinkler.int_count", 0, 100_000, 2)?;
    let mut ints = Vec::with_capacity(int_count as usize);
    for i in 0..int_count {
        ints.push(d.bl(&format!("sprinkler.int[{i}]")));
    }
    let mut sprinkler = SpricadSprinkler {
        points,
        ints,
        flag_180: d.bit("sprinkler.flag180"),
        d188: d.bd("sprinkler.d188"),
        d190: d.bd("sprinkler.d190"),
        d198: d.bd("sprinkler.d198"),
        i1a0: d.bl("sprinkler.i1a0"),
        d1a8: d.bd("sprinkler.d1a8"),
        d1b0: d.bd("sprinkler.d1b0"),
        d1b8: d.bd("sprinkler.d1b8"),
        d1c0: d.bd("sprinkler.d1c0"),
        // Trailing double pair: absent in the demo records.
        d1c8: None,
        d1d0: None,
        ..SpricadSprinkler::default()
    };
    if d.bd_fits(0) {
        sprinkler.d1c8 = Some(d.bd("sprinkler.d1c8"));
    }
    if d.bd_fits(0) {
        sprinkler.d1d0 = Some(d.bd("sprinkler.d1d0"));
    }
    Ok(sprinkler)
}

/// `ItDbProjectData`.
fn project_data<B: DwgBits>(d: &mut Dec<'_, B>) -> Result<SpricadProjectData, DwgError> {
    let version = d.bs("pd.version");
    if !(0..=1).contains(&version) {
        d.note(format!("pd.version implausible: {version}"));
    }
    const STRINGS: [&str; 21] = [
        "pd.projektnummer",
        "pd.projektnummer.dup",
        "pd.bauvorhaben1",
        "pd.bauvorhaben2",
        "pd.bauvorhaben3",
        "pd.objekt",
        "pd.gebaeude",
        "pd.datum",
        "pd.sachbearbeiter",
        "pd.brandgefahr",
        "pd.lagergut",
        "pd.rohrrauigkeit",
        "pd.rohreNachDIN",
        "pd.wassermengeFuerHydrant",
        "pd.spruehWasserBezeichnung",
        "pd.spruehWasserGroesse",
        "pd.str_0x90",
        "pd.str_0x98",
        "pd.str_0xa0",
        "pd.str_0xa8",
        "pd.str_0xb0",
    ];
    let mut strings = Vec::with_capacity(21);
    for name in STRINGS {
        strings.push(d.tv(name));
    }
    let mut ints = [0i32; 7];
    const INTS: [&str; 7] = [
        "pd.rohrNrHydrant",
        "pd.sprinklerNrHydrant",
        "pd.nrWirkflaeche",
        "pd.nrStartSeiteTabelle",
        "pd.nrStartSeiteRohrListe",
        "pd.conversionTableID",
        "pd.pumpenKennlinie",
    ];
    for (slot, name) in INTS.iter().enumerate() {
        ints[slot] = d.bl(name);
    }
    let fluid_density = d.bd("pd.fluidDichte");
    let viscosity = d.bd("pd.viskositaet");
    let pump_curve_limit = d.bd("pd.grenzwertPumpenKennlinie");
    let foam_system = d.bit("pd.schaumLoeschAnlage");
    let calculate_pump_curve = d.bit("pd.calcPumpenKennlinie");
    let system_type = d.bl("pd.anlagenart");
    let units = d.bl("pd.einheit");
    let area_favourability = d.bl("pd.wirkflaeche");
    let unnamed_108 = d.bl("pd.unnamed_108");

    let mut protection_columns: [SpricadProtectionColumn; 5] =
        std::array::from_fn(|_| SpricadProtectionColumn::default());
    let columns = ["D", "R1", "R2", "R3", "R4"];
    for (index, column) in columns.iter().enumerate() {
        protection_columns[index] = SpricadProtectionColumn {
            storage_height_m: d.bd(&format!("pd.lagerhoehen_{column}")),
            water_application_mm_min: d.bd(&format!("pd.wasserBeaufschl_{column}")),
            design_area_m2: d.bd(&format!("pd.wirkflaeche_{column}")),
            max_protection_area_m2: d.bd(&format!("pd.maxSchutzflaeche_{column}")),
            sprinkler_count: d.bl(&format!("pd.anzSprinklerInWirkFl_{column}")),
            additional_sprinkler_count: d.bl(&format!("pd.anzZusSprinklerInWirkFl_{column}")),
            hydraulic_sprinkler_count: d.bl(&format!("pd.anzSprinklerHydrBer_{column}")),
            floor_count: d.bl(&format!("pd.anzGeschEbenen_{column}")),
            max_spacing_m: d.bd(&format!("pd.maxSprinklerAbstand_{column}")),
        };
    }

    let calculation_method = d.bl("pd.berechnungsart");
    let pump_handle = d.handle("pd.pumpe");
    let pressure_at_pump_bar = d.bd("pd.druckAnPumpe");
    let key_sprinkler_handle = d.handle("pd.sprinklerSchluessel");
    let sprinkler_flow_time_handle = d.handle("pd.sprinklerFliesszeit");
    let valve_flow_time_handle = d.handle("pd.ventilFliesszeit");

    let labels_pipe = label_flags(d, "pd.beschriftungRohr")?;
    let labels_branch = label_flags(d, "pd.beschriftungStrangrohr")?;
    let labels_sprinkler = label_flags(d, "pd.beschriftungSprinkler")?;

    let mut result_limits = [0.0; 6];
    const LIMITS: [&str; 6] = [
        "pd.minWasserdurchfluss",
        "pd.maxWasserdurchfluss",
        "pd.minDruckverlust",
        "pd.maxDruckverlust",
        "pd.minFliessgeschwindigkeit",
        "pd.maxFliessgeschwindigkeit",
    ];
    for (slot, name) in LIMITS.iter().enumerate() {
        result_limits[slot] = d.bd(name);
    }
    let worst_sprinkler_handle = d.handle("pd.unguenstigsterSprinkler");
    let data_version = version_block(d, "pd.dataVersion")?;
    let original_data_version = version_block(d, "pd.orgDataVersion")?;
    let handle_seed = d.u64_bll("pd.handseed");
    let guid_bytes = d.bytes("pd.guid", 16);
    let mut guid = [0u8; 16];
    guid.copy_from_slice(&guid_bytes[..16]);

    let impobj_version = d.bs("pd.ia.v_impobj");
    let ia_version = d.bs("pd.ia.version");
    if !(0..=1).contains(&impobj_version) || !(0..=1).contains(&ia_version) {
        d.note(format!(
            "pd.ia.version implausible: {impobj_version}/{ia_version}"
        ));
    }
    let floor_count = d.count("pd.ia.count", 0, 10_000, 2)?;
    let mut floors = Vec::with_capacity(floor_count as usize);
    for i in 0..floor_count {
        d.tv(&format!("pd.ia[{i}].class"));
        floors.push(floor(d, &format!("pd.ia[{i}]"))?);
    }
    let grid_definition = d.tv("pd.gitterDefinition");

    Ok(SpricadProjectData {
        version,
        project_number: strings[0].clone(),
        operator1: strings[2].clone(),
        operator2: strings[3].clone(),
        operator3: strings[4].clone(),
        object: strings[5].clone(),
        building: strings[6].clone(),
        date: strings[7].clone(),
        clerk: strings[8].clone(),
        hazard: strings[9].clone(),
        storage_type: strings[10].clone(),
        roughness_text: strings[11].clone(),
        pipe_standard: strings[12].clone(),
        hydrant_water_text: strings[13].clone(),
        deluge_description: strings[14].clone(),
        deluge_size: strings[15].clone(),
        unnamed_strings: [
            strings[16].clone(),
            strings[17].clone(),
            strings[18].clone(),
            strings[19].clone(),
            strings[20].clone(),
        ],
        hydrant_pipe_number: ints[0],
        hydrant_sprinkler_number: ints[1],
        design_area_number: ints[2],
        results_start_page: ints[3],
        pipe_list_start_page: ints[4],
        conversion_table_id: ints[5],
        pump_curve_index: ints[6],
        fluid_density,
        viscosity,
        pump_curve_limit,
        foam_system,
        calculate_pump_curve,
        system_type,
        units,
        area_favourability,
        unnamed_108,
        protection_columns,
        calculation_method,
        pump_handle,
        pressure_at_pump_bar,
        key_sprinkler_handle,
        sprinkler_flow_time_handle,
        valve_flow_time_handle,
        labels_pipe,
        labels_branch,
        labels_sprinkler,
        result_limits,
        worst_sprinkler_handle,
        data_version,
        original_data_version,
        handle_seed,
        guid,
        floors,
        grid_definition,
    })
}

/// Embedded `ItBeschriftung` (`[BS version][7×B]`).
fn label_flags<B: DwgBits>(
    d: &mut Dec<'_, B>,
    prefix: &str,
) -> Result<SpricadLabelFlags, DwgError> {
    let version = d.bs(&format!("{prefix}.version"));
    if !(0..=1).contains(&version) {
        d.note(format!("{prefix}.version implausible: {version}"));
    }
    let mut flags = [false; 7];
    for (index, flag) in flags.iter_mut().enumerate() {
        *flag = d.bit(&format!("{prefix}.b{index}"));
    }
    Ok(SpricadLabelFlags { version, flags })
}

/// `ItVersion` (`[BS version][BL major][if v<2: BL legacy][BL build]`).
fn version_block<B: DwgBits>(d: &mut Dec<'_, B>, prefix: &str) -> Result<SpricadVersion, DwgError> {
    let version = d.bs(&format!("{prefix}.version"));
    if !(0..=2).contains(&version) {
        d.note(format!("{prefix}.version implausible: {version}"));
    }
    let major = d.bl(&format!("{prefix}.major"));
    let legacy = if version < 2 {
        Some(d.bl(&format!("{prefix}.legacy")))
    } else {
        None
    };
    let build = d.bl(&format!("{prefix}.build"));
    Ok(SpricadVersion {
        version,
        major,
        legacy,
        build,
    })
}

/// `ItFloor` (`[ItImpObj BS][BS][u64 BLL][TV][TV][BL n][n×(H,BL)]`).
fn floor<B: DwgBits>(d: &mut Dec<'_, B>, prefix: &str) -> Result<SpricadFloor, DwgError> {
    let impobj_version = d.bs(&format!("{prefix}.v_impobj"));
    let version = d.bs(&format!("{prefix}.version"));
    if !(0..=1).contains(&impobj_version) || !(0..=1).contains(&version) {
        d.note(format!(
            "{prefix}.version implausible: {impobj_version}/{version}"
        ));
    }
    let id = d.u64_bll(&format!("{prefix}.id64"));
    let name1 = d.tv(&format!("{prefix}.name1"));
    let name2 = d.tv(&format!("{prefix}.name2"));
    let count = d.count(&format!("{prefix}.ref_count"), 0, 10_000, 2)?;
    let mut references = Vec::with_capacity(count as usize);
    for i in 0..count {
        references.push(d.handle(&format!("{prefix}.ref[{i}]")));
        d.bl(&format!("{prefix}.ref_int[{i}]"));
    }
    Ok(SpricadFloor {
        impobj_version,
        version,
        id,
        name1,
        name2,
        references,
    })
}

// ---------------------------------------------------------------------------
// Public entry point
// ---------------------------------------------------------------------------

/// Decode the class fields of one drawing record.
///
/// The reader must be positioned at the first class field (after the common
/// entity/object preamble). On success the returned object is typed and the
/// reader sits after the last class field.
///
/// # Errors
/// [`DwgError::UnknownClass`] for a class without field map, and
/// [`DwgError::Decode`] / [`DwgError::Reader`] for a record that cannot be
/// decoded. Never panics.
pub fn decode_record<B: DwgBits>(
    class: &str,
    handle: u64,
    bits: &mut B,
) -> Result<DecodedRecord, DwgError> {
    let start = bits.position_in_bits();
    let mut d = Dec::new(bits, class, handle);
    let object = match class {
        "ItDbPipe" | "ItDbBranchPipe" => {
            let curve = curve(&mut d)?;
            level_version(&mut d, "pipebase.version");
            let base = pipe_base(&mut d)?;
            level_version(&mut d, "pipe.version");
            let pipe = SpricadPipe {
                curve,
                base,
                is_branch: class == "ItDbBranchPipe",
            };
            if pipe.is_branch {
                SpricadObject::BranchPipe(pipe)
            } else {
                SpricadObject::Pipe(pipe)
            }
        }
        "ItDbSprinkler" => {
            let curve = curve(&mut d)?;
            level_version(&mut d, "sprinklerbase.version");
            let base = sprinkler_base(&mut d);
            level_version(&mut d, "sprinkler.version");
            let mut sprinkler = sprinkler_block(&mut d)?;
            sprinkler.curve = curve;
            sprinkler.base = base;
            SpricadObject::Sprinkler(sprinkler)
        }
        "ItDbHydrant" => {
            let curve = curve(&mut d)?;
            level_version(&mut d, "sprinklerbase.version");
            let base = sprinkler_base(&mut d);
            level_version(&mut d, "hydrant.version");
            let flow_l_min = d.bd("hydrant.flow");
            SpricadObject::Hydrant(SpricadHydrant {
                curve,
                base,
                flow_l_min,
            })
        }
        "ItDbFitting" => {
            let curve = curve(&mut d)?;
            level_version(&mut d, "fitting.version");
            SpricadObject::Fitting(SpricadFitting {
                curve,
                valve_type: None,
                unnamed_110: d.bd("fitting.unnamed_110"),
                count: d.bl("fitting.count"),
                flag_11c: d.bit("fitting.flag11c"),
                unnamed_120: d.bl("fitting.unnamed_120"),
                block_ref: d.handle("fitting.blockRef"),
            })
        }
        "ItDbPump" => {
            let curve = curve(&mut d)?;
            level_version(&mut d, "pump.version");
            SpricadObject::Pump(SpricadPump {
                curve,
                unnamed_110: d.bl("pump.unnamed_110"),
                name: d.tv("pump.name"),
                unnamed_120: d.bl("pump.unnamed_120"),
                reference: d.handle("pump.ref"),
            })
        }
        "ItDbProjectData" => SpricadObject::ProjectData(Box::new(project_data(&mut d)?)),
        other => {
            return Err(DwgError::UnknownClass {
                class: other.to_string(),
                handle,
            })
        }
    };
    d.bits.check_error().map_err(|message| DwgError::Reader {
        class: class.to_string(),
        handle,
        bit_offset: d.offset(),
        message,
    })?;
    Ok(DecodedRecord {
        object,
        fields: d.fields,
        problems: d.problems,
        bits_used: d.bits.position_in_bits() - start,
    })
}
