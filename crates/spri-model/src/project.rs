//! Project container: header/design inputs, network, design areas, results.
//!
//! Header fields follow the `Projektdaten` block of the input files
//! plus the design criteria
//! the standards need. Anything not yet typed goes losslessly into
//! [`Project::legacy`].

use crate::foam::FoamData;
use crate::ids::EmitterId;
use crate::network::Network;
use crate::results::Results;
use crate::tables::ProjectTables;
use crate::units::{Density, Length, Viscosity};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// JSON schema version written into every serialized [`Project`].
///
/// Bump when the shape changes incompatibly; [`Project::from_json`] refuses
/// other versions instead of guessing.
pub const SCHEMA_VERSION: u32 = 2;

/// Project header (Projektdaten).
///
/// String fields carry the `.SPR` `s01…s13` / `SPRINK.DAT` semantics;
/// design criteria come from the stored design data and the standards tables.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct ProjectHeader {
    /// Project number, line 1 (`.SPR` `s01`, `projektnummer`).
    ///
    /// The project sheet edits three lines; line 1 is the legacy
    /// single field, so old records load unchanged.
    pub project_number: String,
    /// Project number, line 2. Empty = not stated.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub project_number_line2: String,
    /// Project number, line 3. Empty = not stated.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub project_number_line3: String,
    /// Operator / client, line 1 (Betreiber; `s02`, `firma`).
    pub operator: String,
    /// Address line 1 (street; `s03`).
    pub street: String,
    /// Address line 2 (city; `s04`).
    pub city: String,
    /// Object / site (Werk/Objekt; `s05`, `objekt`).
    pub object_name: String,
    /// Building, line 1 (Gebäude; `s06`, `gebaeude`).
    ///
    /// The project sheet edits three lines; line 1 is the legacy
    /// single field, so old records load unchanged.
    pub building_name: String,
    /// Building, line 2. Empty = not stated.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub building_line2: String,
    /// Building, line 3. Empty = not stated.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub building_line3: String,
    /// Project date as stored (free-form legacy string; `s07`, `datum`).
    pub date: String,
    /// Clerk / preparer (Sachbearbeiter; `s08`).
    pub clerk: String,
    /// Storage type (Lagerart; `s09`).
    pub storage_type: String,
    /// Storage class / BG (rack protection class; `s10`, e.g. `BG 4.X`).
    ///
    /// For a storage hazard this holds the commodity class
    /// (Class 1…4, CUP, CEP, UUP, UEP, or the VdS wording) in the same record.
    pub storage_class: String,
    /// Ceiling height above the datum, metres (storage hazard dialog).
    #[serde(default)]
    pub storage_ceiling_height_m: f64,
    /// Storage height above the datum, metres (storage hazard dialog); also
    /// mirrored into the design area's `storage_height_m` when one is chosen.
    #[serde(default)]
    pub storage_height_m: f64,
    /// Applied standard as text (e.g. `VdS CEA 4001`, `FM DS 3-0`, `NFPA 13`).
    /// Typed standards live in `spri-design`; this is the project's own record.
    pub standard: String,
    /// Hazard class (Brandgefahr; `s12`-adjacent header string).
    pub hazard_class: String,
    /// Design density (Mindest-Wasserbeaufschlagung) in mm/min.
    pub design_density_mm_min: f64,
    /// Design area (Wirkfläche) in m².
    pub design_area_m2: f64,
    /// Required discharge duration in minutes (Auslegungsdauer, per standard).
    pub design_duration_min: f64,
    /// Hose allowance (Schlauchwasser) in l/min.
    pub hose_allowance_l_min: f64,
    /// Default Hazen-Williams C-factor for pipes without override
    /// (`.SPR` `s11` C-Wert text, default 120).
    pub c_value_default: f64,
    /// Pipe standard, e.g. `DIN 2448/2458` (`.SPR` `s12`, `rohreNachDIN`).
    pub pipe_standard: String,
    /// Fluid designation (water, premix …; `spruehWasserBezeichnung` /
    /// `PREMIX.DAT` table name when applicable).
    pub fluid_name: String,
    /// Fluid density ρ in kg/m³ (`fluidDichte`;
    /// water default 1000).
    pub fluid_density: Density,
    /// Kinematic viscosity ν in m²/s (`viskositaet` mm²/s in the input files;
    /// water default 1.5658004880130292 mm²/s).
    pub fluid_viscosity: Viscosity,
    /// Pipe friction law for the whole project (Berechnungsart): Hazen–Williams
    /// (default, water), Darcy–Weisbach (foam-filled pipes, high-pressure
    /// water mist, other fluids) or the power-law premix model.
    ///
    /// This is the single typed form of the `Sprink.dat` final-line field 6:
    /// the extended format writes it as `Method` 0/1/2, the older format
    /// writes the same column as the
    /// `schaumLoeschAnlage` 0/1 flag. [`FrictionMethod::dat_method`] and
    /// [`ProjectHeader::set_dat_method`] are the only conversion, and the
    /// legacy foam flag is derived from it ([`ProjectHeader::dat_foam_flag`]).
    #[serde(default)]
    pub friction_method: FrictionMethod,
    /// Default absolute pipe roughness ε for Darcy–Weisbach (pipes without
    /// their own `Pipe::roughness`). `None` = the standard's value
    /// ([`ProjectHeader::effective_default_roughness`]).
    #[serde(default)]
    pub default_roughness: Option<Length>,
    /// Foam-system data (Schaumlöschanlage): premix selection, proportioner,
    /// concentrate sizing. `None` = not a foam project.
    #[serde(default)]
    pub foam: Option<FoamData>,
    /// Project supply-flow limit, l/min. `0` = no limit;
    /// exceeding it produces a warning.
    #[serde(default)]
    pub limit_flow_l_min: f64,
    /// Default equivalent length of one reducer/increaser, metres.
    /// `0` is the NFPA 13 28.2.4.8.1(10) default; the VdS table has no
    /// reducer row either. A pipe can override it.
    #[serde(default)]
    pub reducer_equivalent_length_m: f64,
    /// Whether the project is a foam system (`Schaumlöschanlage`).
    ///
    /// Orthogonal to the wet/dry/deluge/pre-action system type. `false` turns
    /// the foam calculation and `SPRI_FOAM` off while keeping the stored foam
    /// data for a later re-enable. Old records without this key inherit
    /// `foam.is_some()` during [`Project::from_json`] migration.
    #[serde(default)]
    pub foam_enabled: bool,
    /// The user accepted calculating with methods that have not been verified
    /// against another program (Darcy–Weisbach, the power-law premix model
    /// and every foam calculation; see [`ProjectHeader::uses_untested_methods`]).
    /// Without it the plugin refuses to calculate such a project.
    #[serde(default)]
    pub untested_methods_accepted: bool,
    /// Hydrant allowance water quantity (Wassermenge für Hydrant), l/min.
    /// `0` = no hydrant allowance.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub hydrant_water_l_min: f64,
    /// Pipe number of the hydrant allowance (Rohrnummer des Hydranten),
    /// free text: the pipe whose sprinkler row is exempt from the hydrant
    /// demand.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub hydrant_pipe_number: String,
    /// Sprinkler number of the hydrant allowance (Sprinklernummer des
    /// Hydranten), free text.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub hydrant_sprinkler_number: String,
    /// Active design area number (Nummer der Wirkfläche), free text; empty =
    /// use the first area / ask when several areas exist.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub active_area_number: String,
    /// Which design area evaluation the user selected (Wirkfläche:
    /// günstigste / ungünstigste).
    #[serde(default, skip_serializing_if = "is_least_favourable")]
    pub active_area_favourability: AreaFavourability,
    /// Start page of the calculation-results table (Startseite
    /// Berechnungsergebnisse), 1-based.
    #[serde(
        default = "default_start_page",
        skip_serializing_if = "is_default_start_page"
    )]
    pub results_start_page: i32,
    /// Start page of the pipe list (Startseite Rohrliste), 1-based.
    #[serde(
        default = "default_start_page",
        skip_serializing_if = "is_default_start_page"
    )]
    pub pipe_list_start_page: i32,
    /// Deluge-system description (Bezeichnung SWLA).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub deluge_description: String,
    /// Deluge-system size (Größe SWLA).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub deluge_size: String,
    /// Installer company (Errichter) on the report cover; empty = not stated
    /// (legacy `erricht1`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub installer_name: String,
    /// Installer address line 1 (street; legacy `erricht2`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub installer_street: String,
    /// Installer address line 2 (city; legacy `erricht3`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub installer_city: String,
    /// Company-library id the installer block was copied from.
    ///
    /// The project copy above is the only cover source; this id only enables
    /// a later "update from library". Empty = typed by hand / no source.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub installer_company_id: String,
    /// Company name the installer block was copied from, kept even
    /// when the library entry is deleted.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub installer_company_name: String,
    /// Company-library id the operator block was copied from.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub operator_company_id: String,
    /// Company name the operator block was copied from.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub operator_company_name: String,
    /// `Project management` text of the project-data page.
    ///
    /// The field is stored verbatim and
    /// printed on the cover. Empty = not stated.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub project_management: String,
    /// Floor (Geschoss) printed on the cover and pump diagram; empty = not
    /// stated.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub report_floor: String,
    /// Design-area number printed on the cover/diagram when no design-area
    /// object supplies one; empty = not stated.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub report_area_number: String,
}

/// Legacy keys of the cover block promoted to [`ProjectHeader`] fields.
///
/// Records written before the typed fields existed carry them in
/// [`Project::legacy`]; they are read once while loading and removed on save.
pub const LEGACY_COVER_KEYS: [&str; 8] = [
    "ocs.report.installer",
    "ocs.report.installer_street",
    "ocs.report.installer_city",
    "ocs.report.favourable",
    "ocs.report.unfavourable",
    "ocs.report.vorgabe",
    "ocs.report.floor",
    "ocs.report.area_no",
];

/// Which design area is evaluated (Wirkfläche: günstigste / ungünstigste).
///
/// Default is the most unfavourable area, as in the project dialog
/// (default `UnguenstigsteWirkFlaeche`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum AreaFavourability {
    /// Most favourable area (günstigste Wirkfläche) — lowest required supply
    /// pressure.
    MostFavourable,
    /// Most unfavourable area (ungünstigste Wirkfläche) — highest required
    /// supply pressure.
    #[default]
    LeastFavourable,
}

impl AreaFavourability {
    /// Message-catalog key for the dialog choice.
    pub fn label_key(self) -> &'static str {
        match self {
            AreaFavourability::MostFavourable => "dialog.favourability.most",
            AreaFavourability::LeastFavourable => "dialog.favourability.least",
        }
    }

    /// English label with the German term.
    pub fn label(self) -> &'static str {
        match self {
            AreaFavourability::MostFavourable => "Most favourable (günstigste)",
            AreaFavourability::LeastFavourable => "Most unfavourable (ungünstigste)",
        }
    }
}

/// Serde skip helper: `0.0` is the absent default.
fn is_zero(value: &f64) -> bool {
    *value == 0.0
}

/// Serde default for the start-page fields: page 1.
fn default_start_page() -> i32 {
    1
}

/// Serde skip helper: page 1 is the absent default.
fn is_default_start_page(value: &i32) -> bool {
    *value == default_start_page()
}

/// Serde skip helper: the least favourable area is the default.
fn is_least_favourable(value: &AreaFavourability) -> bool {
    *value == AreaFavourability::LeastFavourable
}

/// Pipe friction law of a project (Berechnungsart).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum FrictionMethod {
    /// Hazen–Williams with the pipe's C-factor (water; the default).
    #[default]
    HazenWilliams,
    /// Darcy–Weisbach with Colebrook–White (fluid density + viscosity and the
    /// pipe roughness ε are required).
    DarcyWeisbach,
    /// Power-law (non-Newtonian) fluid model for foam premix
    /// (Metzner–Reed). The flow-behaviour index
    /// `n`, consistency coefficient `K` and density ρ come from the selected
    /// premix ([`FoamData::premix`]).
    PowerLaw,
}

impl FrictionMethod {
    /// `Sprink.dat` line 27 field 6 as `Method`: 0 = Hazen–Williams,
    /// 1 = Darcy–Weisbach, 2 = power law.
    pub fn dat_method(self) -> i32 {
        match self {
            FrictionMethod::HazenWilliams => 0,
            FrictionMethod::DarcyWeisbach => 1,
            FrictionMethod::PowerLaw => 2,
        }
    }

    /// Parses the `Method` value. Unknown values keep the Hazen–Williams
    /// default instead of failing an otherwise readable file.
    pub fn from_dat_method(value: i32) -> Self {
        match value {
            1 => FrictionMethod::DarcyWeisbach,
            2 => FrictionMethod::PowerLaw,
            _ => FrictionMethod::HazenWilliams,
        }
    }

    /// The older `schaumLoeschAnlage` value of the same column: one boolean that
    /// is set for every non-Hazen method (foam ⇒ Darcy). Derived so the
    /// older export cannot disagree with the method.
    pub fn legacy_foam_flag(self) -> bool {
        self != FrictionMethod::HazenWilliams
    }
}

impl ProjectHeader {
    /// `true` when the project calculates with a method that has not been
    /// verified against another program: Darcy–Weisbach, the power-law premix
    /// model, or any foam calculation.
    pub fn uses_untested_methods(&self) -> bool {
        self.friction_method != FrictionMethod::HazenWilliams || self.foam_enabled
    }

    /// `Sprink.dat` line 27 field 6 as `Method` (0/1/2), read from the
    /// typed friction law. The one place the file value is produced.
    pub fn dat_method(&self) -> i32 {
        self.friction_method.dat_method()
    }

    /// Sets the typed friction law from the DAT `Method` value (0/1/2).
    ///
    /// This is the DAT import path: the file column is the only input, the
    /// value maps onto [`Self::friction_method`] and nothing is stored twice.
    pub fn set_dat_method(&mut self, method: i32) {
        self.friction_method = FrictionMethod::from_dat_method(method);
    }

    /// The older `schaumLoeschAnlage` value of line 27 field 6, derived from the
    /// method (one source: [`Self::dat_method`]). `true` for Darcy and power
    /// law, which is exactly the older "foam ⇒ Darcy" equivalence.
    pub fn dat_foam_flag(&self) -> bool {
        self.friction_method.legacy_foam_flag()
    }

    /// Operator (Betreiber) header block lines 1…3: `operator`, `street`,
    /// `city`.
    pub fn operator_lines(&self) -> [&str; 3] {
        [&self.operator, &self.street, &self.city]
    }

    /// Writes the operator header block lines 1…3 (see [`Self::operator_lines`]).
    pub fn set_operator_lines(&mut self, [line1, line2, line3]: [String; 3]) {
        self.operator = line1;
        self.street = line2;
        self.city = line3;
    }

    /// Installer (Errichter) header block lines 1…3 (`installer_*`).
    pub fn installer_lines(&self) -> [&str; 3] {
        [
            &self.installer_name,
            &self.installer_street,
            &self.installer_city,
        ]
    }

    /// Writes the installer header block lines 1…3.
    pub fn set_installer_lines(&mut self, [line1, line2, line3]: [String; 3]) {
        self.installer_name = line1;
        self.installer_street = line2;
        self.installer_city = line3;
    }

    /// Building (Gebäude) header block lines 1…3; line 1 is the
    /// single-field `building_name`.
    pub fn building_lines(&self) -> [&str; 3] {
        [
            &self.building_name,
            &self.building_line2,
            &self.building_line3,
        ]
    }

    /// Writes the building header block lines 1…3.
    pub fn set_building_lines(&mut self, [line1, line2, line3]: [String; 3]) {
        self.building_name = line1;
        self.building_line2 = line2;
        self.building_line3 = line3;
    }

    /// Project number (Projekt-Nr.) header block lines 1…3; line 1 is the
    /// single-field `project_number`.
    pub fn project_number_lines(&self) -> [&str; 3] {
        [
            &self.project_number,
            &self.project_number_line2,
            &self.project_number_line3,
        ]
    }

    /// Writes the project-number header block lines 1…3.
    pub fn set_project_number_lines(&mut self, [line1, line2, line3]: [String; 3]) {
        self.project_number = line1;
        self.project_number_line2 = line2;
        self.project_number_line3 = line3;
    }

    /// Default roughness ε when the project sets none: VdS CEA 4001 F-12 gives
    /// k = 0.5 mm for steel; NFPA 13 Table
    /// A.27.2.4.8.2 pairs ε with C: steel 0.004 in (0.1016 mm) at C = 120, the
    /// project default C (0.0018 in is the C = 143 new-steel row).
    pub fn effective_default_roughness(&self) -> Length {
        if let Some(roughness) = self.default_roughness {
            return roughness;
        }
        let standard = self.standard.to_ascii_lowercase();
        if standard.contains("vds") || standard.contains("cea") {
            Length::from_mm(0.5)
        } else {
            Length::from_mm(0.004 * 25.4)
        }
    }

    /// Header with the water defaults (C = 120, ρ = 1000 kg/m³,
    /// ν = 1.5658004880130292 mm²/s).
    pub fn with_water_defaults() -> Self {
        Self {
            c_value_default: 120.0,
            pipe_standard: "DIN EN 10255 / 10220 (DIN 2440/2448/2458)".to_string(),
            fluid_name: "Water".to_string(),
            fluid_density: Density::from_kg_m3(1000.0),
            fluid_viscosity: Viscosity::from_mm2_s(1.5658004880130292),
            results_start_page: 1,
            pipe_list_start_page: 1,
            ..Self::default()
        }
    }
}

/// Protection column of the ceiling/rack matrix (Decken-/Regalschutz).
///
/// The project dialog shows a 9-row × 5-column table
/// (`DeckenRegalSchutz`: `Deckenschutz` plus
/// `Regalschutz a…d`). Each column is stored as one [`DesignArea`]; ceiling
/// protection is the P0 column.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ProtectionColumn {
    /// Ceiling protection (Deckenschutz) — the P0 column.
    #[default]
    Ceiling,
    /// Rack protection 1 (Regalschutz 1) — P1 column.
    Rack1,
    /// Rack protection 2 (Regalschutz 2) — P1 column.
    Rack2,
    /// Rack protection 3 (Regalschutz 3) — P1 column.
    Rack3,
    /// Rack protection 4 (Regalschutz 4) — P1 column.
    Rack4,
}

impl ProtectionColumn {
    /// Every column in dialog order (`Deckenschutz`, `Regalschutz 1…4`).
    pub const ALL: [ProtectionColumn; 5] = [
        ProtectionColumn::Ceiling,
        ProtectionColumn::Rack1,
        ProtectionColumn::Rack2,
        ProtectionColumn::Rack3,
        ProtectionColumn::Rack4,
    ];

    /// Column index 0…4 (ceiling = 0).
    pub fn index(self) -> usize {
        match self {
            ProtectionColumn::Ceiling => 0,
            ProtectionColumn::Rack1 => 1,
            ProtectionColumn::Rack2 => 2,
            ProtectionColumn::Rack3 => 3,
            ProtectionColumn::Rack4 => 4,
        }
    }

    /// English label with the German term.
    pub fn label(self) -> &'static str {
        match self {
            ProtectionColumn::Ceiling => "Ceiling protection (Deckenschutz)",
            ProtectionColumn::Rack1 => "Rack protection 1 (Regalschutz 1)",
            ProtectionColumn::Rack2 => "Rack protection 2 (Regalschutz 2)",
            ProtectionColumn::Rack3 => "Rack protection 3 (Regalschutz 3)",
            ProtectionColumn::Rack4 => "Rack protection 4 (Regalschutz 4)",
        }
    }

    /// Default design-area number when the matrix creates the column.
    pub fn default_number(self) -> &'static str {
        match self {
            ProtectionColumn::Ceiling => "Deckenschutz",
            ProtectionColumn::Rack1 => "Regalschutz 1",
            ProtectionColumn::Rack2 => "Regalschutz 2",
            ProtectionColumn::Rack3 => "Regalschutz 3",
            ProtectionColumn::Rack4 => "Regalschutz 4",
        }
    }
}

/// Design area (Wirkfläche) — one row of the coverage table
/// plus its member emitters.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DesignArea {
    /// Stable id (referenced from [`crate::network::Emitter::design_area`]).
    pub id: crate::ids::DesignAreaId,
    /// Presentation number/name (legacy column name: `Deckenschutz`,
    /// `Regalschutz1..4`, or a run name like `S1`).
    pub number: String,
    /// Optional human label.
    pub label: String,
    /// Emitters (sprinklers) that are members of this design area.
    pub members: Vec<EmitterId>,
    /// Target / minimum design density in mm/min
    /// (Mindest-Wasserbeaufschlagung).
    pub target_density_mm_min: f64,
    /// Design area in m² (Wirkfläche).
    pub area_m2: f64,
    /// Storage height in m (Lagerhöhe).
    pub storage_height_m: f64,
    /// Maximum protection area per sprinkler in m².
    pub max_protection_area_m2: f64,
    /// Number of sprinklers in the design area (Anzahl Sprinkler).
    pub sprinkler_count: i32,
    /// Additional sprinklers (Zusatz-Sprinkler).
    pub additional_sprinkler_count: i32,
    /// Of which hydrants (davon Hydranten).
    pub hydrant_count: i32,
    /// Number of floor levels covered (Geschossebenen).
    pub floor_count: i32,
    /// Maximum sprinkler spacing in m (max. Sprinklerabstand).
    pub max_spacing_m: f64,
    /// Protection column of the ceiling/rack matrix;
    /// older design areas default to ceiling protection.
    #[serde(default)]
    pub column: ProtectionColumn,
    /// Number of sprinklers actually considered hydraulically
    /// (Anzahl der davon hydraulisch berücksichtigten Sprinkler, matrix row 7).
    /// `0` = not recorded.
    #[serde(default)]
    pub hydraulic_sprinkler_count: i32,
    /// Group the area belongs to (project tree `Floors › Group`); empty = no group.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub group: String,
}

impl DesignArea {
    /// New design area with no members and the given density/area.
    pub fn new(
        id: crate::ids::DesignAreaId,
        number: impl Into<String>,
        target_density_mm_min: f64,
        area_m2: f64,
    ) -> Self {
        Self {
            id,
            number: number.into(),
            label: String::new(),
            members: Vec::new(),
            target_density_mm_min,
            area_m2,
            storage_height_m: 0.0,
            max_protection_area_m2: 0.0,
            sprinkler_count: 0,
            additional_sprinkler_count: 0,
            hydrant_count: 0,
            floor_count: 1,
            max_spacing_m: 0.0,
            column: ProtectionColumn::Ceiling,
            hydraulic_sprinkler_count: 0,
            group: String::new(),
        }
    }

    /// The nine matrix rows in dialog order.
    ///
    /// Units: row 0 m, row 1 mm/min, rows 2/3 m², rows 4…7 counts, row 8 m.
    pub fn protection_rows(&self) -> [f64; 9] {
        [
            self.storage_height_m,
            self.target_density_mm_min,
            self.area_m2,
            self.max_protection_area_m2,
            self.sprinkler_count as f64,
            self.additional_sprinkler_count as f64,
            self.hydraulic_sprinkler_count as f64,
            self.floor_count as f64,
            self.max_spacing_m,
        ]
    }

    /// Writes one matrix row (0…8, see [`Self::protection_rows`]); count rows
    /// are rounded and clamped to `≥ 0`, values must be finite.
    pub fn set_protection_row(&mut self, row: usize, value: f64) -> Result<(), &'static str> {
        if !value.is_finite() || value < 0.0 {
            return Err("protection matrix values must be finite and >= 0");
        }
        let count = || value.round().clamp(0.0, i32::MAX as f64) as i32;
        match row {
            0 => self.storage_height_m = value,
            1 => self.target_density_mm_min = value,
            2 => self.area_m2 = value,
            3 => self.max_protection_area_m2 = value,
            4 => self.sprinkler_count = count(),
            5 => self.additional_sprinkler_count = count(),
            6 => self.hydraulic_sprinkler_count = count(),
            7 => self.floor_count = count(),
            8 => self.max_spacing_m = value,
            _ => return Err("protection matrix has nine rows (0..=8)"),
        }
        Ok(())
    }
}

/// A complete project: header, network, design areas, results, and the
/// lossless legacy overflow.
///
/// The whole thing (model + results) round-trips through JSON with a
/// [`SCHEMA_VERSION`] tag.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Project {
    /// JSON schema version; see [`SCHEMA_VERSION`].
    pub schema_version: u32,
    /// Project header / design inputs.
    pub header: ProjectHeader,
    /// The network graph.
    pub network: Network,
    /// Design areas (Wirkflächen), in legacy column order.
    pub design_areas: Vec<DesignArea>,
    /// Calculation results, once solved (`None` before the first solve).
    pub results: Option<Results>,
    /// Lossless storage for legacy fields not yet typed, keyed by a namespaced
    /// string (e.g. `spr.gridLimits`, `spr.stampSheet`, `spr.outputConfig`,
    /// `spr.extElements`, `spr.sprinklerTypes`, `spr.results` — the
    /// imported format's blocks). Importers MUST put every field they
    /// cannot map into a typed field here so the import stays lossless.
    pub legacy: BTreeMap<String, serde_json::Value>,
    /// Project-owned table snapshots (the used subset of every catalog the
    /// calculation reads). The library is only read when a value is chosen.
    #[serde(default)]
    pub tables: ProjectTables,
    /// Floors (Etagenverwaltung): names, descriptions, visibility. An element's floor
    /// is stored on its drawing stamp; the calculation does not use floors.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub floors: Vec<Floor>,
    /// Name of the current floor (new elements go there); empty = none.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub current_floor: String,
}

/// One floor of the drawing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Floor {
    /// Unique name (e.g. "EG", "OG 1").
    pub name: String,
    /// Free description.
    #[serde(default)]
    pub description: String,
    /// Whether the floor's elements are drawn.
    #[serde(default = "floor_visible_default")]
    pub visible: bool,
}

fn floor_visible_default() -> bool {
    true
}

impl Project {
    /// New empty project at the current schema version with water defaults.
    pub fn new() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            header: ProjectHeader::with_water_defaults(),
            network: Network::new(),
            design_areas: Vec::new(),
            results: None,
            legacy: BTreeMap::new(),
            tables: ProjectTables::default(),
            floors: Vec::new(),
            current_floor: String::new(),
        }
    }

    /// Serialize to pretty-printed JSON.
    pub fn to_json(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string_pretty(self)
    }

    /// Promote the legacy cover keys into typed [`ProjectHeader`] fields.
    ///
    /// Migration only: the legacy keys stay in [`Project::legacy`] until the
    /// next save ([`Project::remove_legacy_cover_keys`]), so an older writer
    /// still sees them. Typed values that are already set win.
    pub fn migrate_legacy_cover(&mut self) {
        let text = |key: &str| -> String {
            self.legacy
                .get(key)
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .to_string()
        };
        if self.header.installer_name.is_empty()
            && self.header.installer_street.is_empty()
            && self.header.installer_city.is_empty()
        {
            self.header.installer_name = text("ocs.report.installer");
            self.header.installer_street = text("ocs.report.installer_street");
            self.header.installer_city = text("ocs.report.installer_city");
        }
        // `ocs.report.vorgabe` is intentionally only removed on save: the
        // calculated-for tick is the calculation mode in the plugin settings, not a
        // second stored cover value.
        // The two cover tick boxes are the active-area choice. Old records
        // carry them as booleans; an explicit typed MostFavourable wins.
        let legacy_favourable = self
            .legacy
            .get("ocs.report.favourable")
            .and_then(serde_json::Value::as_bool);
        let legacy_unfavourable = self
            .legacy
            .get("ocs.report.unfavourable")
            .and_then(serde_json::Value::as_bool);
        if legacy_favourable == Some(true)
            && self.header.active_area_favourability != AreaFavourability::MostFavourable
        {
            self.header.active_area_favourability = AreaFavourability::MostFavourable;
        } else if legacy_unfavourable == Some(true) && legacy_favourable != Some(true) {
            self.header.active_area_favourability = AreaFavourability::LeastFavourable;
        }
        if self.header.report_floor.is_empty() {
            self.header.report_floor = text("ocs.report.floor");
        }
        if self.header.report_area_number.is_empty() {
            self.header.report_area_number = text("ocs.report.area_no");
        }
    }

    /// Recompute the derived [`crate::network::Pipe::inner_diameter`] cache from the project
    /// table snapshots. The cache is never serialized; the snapshot is the
    /// stored source.
    pub fn sync_derived_inner_diameters(&mut self) {
        let tables = self.tables.clone();
        for pipe in self.network.pipes.values_mut() {
            pipe.inner_diameter = tables
                .pipe_inner_diameter_mm(pipe.material.as_deref(), pipe.nominal_dn)
                .map(crate::units::Length::from_mm)
                .unwrap_or_else(crate::units::Length::zero);
        }
    }

    /// Drop the migrated cover keys from [`Project::legacy`] on save.
    pub fn remove_legacy_cover_keys(&mut self) {
        for key in LEGACY_COVER_KEYS {
            self.legacy.remove(key);
        }
    }

    /// Parse from JSON, checking the schema version.
    ///
    /// # Errors
    /// [`ModelError`](crate::ModelError) on malformed JSON or a schema version
    /// other than [`SCHEMA_VERSION`].
    pub fn from_json(json: &str) -> Result<Self, crate::ModelError> {
        let value: serde_json::Value = serde_json::from_str(json)?;
        let version = value
            .get("schema_version")
            .and_then(|v| v.as_u64())
            .ok_or(crate::ModelError::MissingSchemaVersion)?;
        // Version 1 is the pre-table schema. Its `tables` section is absent
        // and defaults to empty; the library-backed fill happens in
        // `spri-ocs::persist::migrate_project` (or the caller's migration).
        if version != 1 && version != SCHEMA_VERSION as u64 {
            return Err(crate::ModelError::UnsupportedSchemaVersion {
                found: version as u32,
                supported: SCHEMA_VERSION,
            });
        }
        // Additive migration: records written before the foam
        // checkbox carry no `foam_enabled`; a project with foam data was a
        // foam system under the old system-type list.
        let had_flag = value
            .get("header")
            .and_then(|header| header.get("foam_enabled"))
            .is_some();
        let had_legacy_system_foam = value
            .get("legacy")
            .and_then(|legacy| legacy.get("ocs.plugin_settings"))
            .and_then(|settings| settings.get("system"))
            .and_then(|system| system.as_str())
            .is_some_and(|system| system == "foam");
        let mut value = value;
        if had_legacy_system_foam {
            if let Some(settings) = value
                .get_mut("legacy")
                .and_then(|legacy| legacy.get_mut("ocs.plugin_settings"))
                .and_then(|settings| settings.as_object_mut())
            {
                settings.insert(
                    "system".to_string(),
                    serde_json::Value::String("wet".to_string()),
                );
            }
        }
        let mut project: Self = serde_json::from_value(value)?;
        project.schema_version = SCHEMA_VERSION;
        if !had_flag {
            project.header.foam_enabled = project.header.foam.is_some() || had_legacy_system_foam;
        }
        project.migrate_legacy_cover();
        Ok(project)
    }
}

impl Default for Project {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dat_method_round_trips_all_three_v6_values() {
        // The DAT final-line field 6 is `Method` 0/1/2. It must survive
        // model → field → model unchanged, and the older foam boolean derives
        // from it instead of being stored a second time.
        for (method, expected, foam) in [
            (0, FrictionMethod::HazenWilliams, false),
            (1, FrictionMethod::DarcyWeisbach, true),
            (2, FrictionMethod::PowerLaw, true),
        ] {
            let mut header = ProjectHeader::with_water_defaults();
            header.set_dat_method(method);
            assert_eq!(header.friction_method, expected, "method {method}");
            assert_eq!(header.dat_method(), method, "method {method} round trip");
            assert_eq!(header.dat_foam_flag(), foam, "v5 foam flag of {method}");
        }

        // Unknown file values fall back to the water law (the importer reports
        // them separately) instead of inventing a method.
        let mut header = ProjectHeader::with_water_defaults();
        header.set_dat_method(7);
        assert_eq!(header.dat_method(), 0);
    }

    #[test]
    fn project_json_roundtrip_and_version_gate() {
        let mut project = Project::new();
        project.header.project_number = "P-42".to_string();
        project.legacy.insert(
            "spr.gridLimits".to_string(),
            serde_json::json!({"d+0x10": 12000.0}),
        );

        let json = project.to_json().unwrap();
        let back = Project::from_json(&json).unwrap();
        assert_eq!(project, back);
        assert!(json.contains("\"schema_version\""));

        // Wrong version is rejected.
        let wrong = json.replace(
            &format!("\"schema_version\": {SCHEMA_VERSION}"),
            "\"schema_version\": 99",
        );
        match Project::from_json(&wrong) {
            Err(crate::ModelError::UnsupportedSchemaVersion {
                found: 99,
                supported: SCHEMA_VERSION,
            }) => {}
            other => panic!("expected version error, got {other:?}"),
        }

        // Missing version is rejected.
        assert!(matches!(
            Project::from_json("{}"),
            Err(crate::ModelError::MissingSchemaVersion)
        ));
    }

    #[test]
    fn old_foam_projects_enable_the_foam_flag_during_migration() {
        let mut project = Project::new();
        project.header.foam = Some(crate::foam::FoamData::default());
        project.header.foam_enabled = false;
        project.legacy.insert(
            "ocs.plugin_settings".to_string(),
            serde_json::json!({"system": "foam"}),
        );
        let json = project.to_json().unwrap();
        let mut value: serde_json::Value = serde_json::from_str(&json).unwrap();
        value["header"]
            .as_object_mut()
            .expect("header object")
            .remove("foam_enabled");
        let migrated =
            Project::from_json(&serde_json::to_string(&value).unwrap()).expect("old record loads");
        assert!(migrated.header.foam_enabled, "foam data implies foam on");
        assert_eq!(
            migrated.legacy["ocs.plugin_settings"]["system"],
            serde_json::json!("wet"),
            "legacy system type is migrated to wet + foam flag"
        );
    }

    #[test]
    fn protection_rows_round_trip_the_matrix_columns() {
        let mut area = DesignArea::new(crate::ids::DesignAreaId::new(), "Deckenschutz", 5.0, 144.0);
        area.column = ProtectionColumn::Ceiling;
        area.storage_height_m = 3.5;
        area.sprinkler_count = 12;
        let rows = area.protection_rows();
        assert_eq!(rows[0], 3.5);
        assert_eq!(rows[1], 5.0);
        assert_eq!(rows[2], 144.0);
        assert_eq!(rows[4], 12.0);

        area.set_protection_row(6, 11.4).expect("count row rounds");
        assert_eq!(area.hydraulic_sprinkler_count, 11);
        area.set_protection_row(8, 3.2).expect("spacing row");
        assert_eq!(area.max_spacing_m, 3.2);
        assert!(area.set_protection_row(0, -1.0).is_err());
        assert!(area.set_protection_row(9, 1.0).is_err());

        // The column and the hydraulic count survive a JSON round trip with
        // the `serde(default)` compatibility of older drawings.
        let json = serde_json::to_string(&area).unwrap();
        let back: DesignArea = serde_json::from_str(&json).unwrap();
        assert_eq!(back.column, ProtectionColumn::Ceiling);
        assert_eq!(back.hydraulic_sprinkler_count, 11);
    }

    #[test]
    fn project_dialog_gap_fields_round_trip_and_default_on_old_records() {
        let mut project = Project::new();
        project.header.hydrant_water_l_min = 400.0;
        project.header.hydrant_pipe_number = "R1".to_string();
        project.header.hydrant_sprinkler_number = "S3".to_string();
        project.header.active_area_number = "2".to_string();
        project.header.active_area_favourability = AreaFavourability::MostFavourable;
        project.header.results_start_page = 3;
        project.header.pipe_list_start_page = 7;
        project.header.deluge_description = "Sprühflut Halle".to_string();
        project.header.deluge_size = "DN 100".to_string();

        let json = project.to_json().expect("serialize");
        let back = Project::from_json(&json).expect("parse");
        assert_eq!(back.header, project.header);

        // Old records without the new keys keep the documented defaults.
        let mut value: serde_json::Value = serde_json::from_str(&json).expect("json value");
        let header = value["header"].as_object_mut().expect("header object");
        for key in [
            "hydrant_water_l_min",
            "hydrant_pipe_number",
            "hydrant_sprinkler_number",
            "active_area_number",
            "active_area_favourability",
            "results_start_page",
            "pipe_list_start_page",
            "deluge_description",
            "deluge_size",
        ] {
            header.remove(key);
        }
        let old = Project::from_json(&serde_json::to_string(&value).expect("json"))
            .expect("old record loads");
        assert_eq!(old.header.hydrant_water_l_min, 0.0);
        assert!(old.header.hydrant_pipe_number.is_empty());
        assert!(old.header.active_area_number.is_empty());
        assert_eq!(
            old.header.active_area_favourability,
            AreaFavourability::LeastFavourable
        );
        assert_eq!(old.header.results_start_page, 1);
        assert_eq!(old.header.pipe_list_start_page, 1);
        assert!(old.header.deluge_description.is_empty());
    }

    #[test]
    fn header_blocks_round_trip_and_old_single_line_values_stay_on_line1() {
        // Operator, installer, building and project number are
        // three-line blocks; the single field is line 1. An old record
        // has only the single fields and must load with lines 2/3 empty.
        let mut project = Project::new();
        project.header.project_number = "P-1".to_string();
        project.header.project_number_line2 = "Los 2".to_string();
        project.header.project_number_line3 = "Bauabschnitt 3".to_string();
        project.header.set_operator_lines([
            "Beispiel Betreiber".to_string(),
            "Betreiberstraße 1".to_string(),
            "11111 Betreiberstadt".to_string(),
        ]);
        project.header.set_installer_lines([
            "Beispiel Errichter".to_string(),
            "Errichterstraße 2".to_string(),
            "22222 Errichterstadt".to_string(),
        ]);
        project.header.set_building_lines([
            "Halle 1".to_string(),
            "Ebene 2".to_string(),
            "Gebäudeteil C".to_string(),
        ]);
        project.header.project_management = "Projektleitung".to_string();
        project.header.installer_company_id = "c-0001".to_string();
        project.header.installer_company_name = "Beispiel Errichter".to_string();
        project.header.operator_company_id = "c-0002".to_string();
        project.header.operator_company_name = "Beispiel Betreiber".to_string();

        let json = project.to_json().expect("serialize");
        let back = Project::from_json(&json).expect("parse");
        assert_eq!(back.header, project.header);
        assert_eq!(
            back.header.building_lines(),
            ["Halle 1", "Ebene 2", "Gebäudeteil C"]
        );
        assert_eq!(back.header.project_number_lines()[2], "Bauabschnitt 3");

        // A record from before the three-line blocks: only the old fields.
        let mut value: serde_json::Value = serde_json::from_str(&json).expect("json value");
        let header = value["header"].as_object_mut().expect("header object");
        for key in [
            "project_number_line2",
            "project_number_line3",
            "building_line2",
            "building_line3",
            "project_management",
            "installer_company_id",
            "installer_company_name",
            "operator_company_id",
            "operator_company_name",
        ] {
            header.remove(key);
        }
        let old = Project::from_json(&serde_json::to_string(&value).expect("json"))
            .expect("old record loads");
        assert_eq!(old.header.project_number, "P-1");
        assert!(old.header.project_number_line2.is_empty());
        assert!(old.header.project_number_line3.is_empty());
        assert_eq!(old.header.building_name, "Halle 1");
        assert!(old.header.building_line2.is_empty());
        assert!(old.header.building_line3.is_empty());
        assert!(old.header.project_management.is_empty());
        assert!(old.header.installer_company_id.is_empty());
    }

    #[test]
    fn legacy_cover_keys_are_promoted_and_removed_on_save() {
        // The cover block was once stored as untyped legacy keys. Loading such
        // a record must fill the typed header fields once; the keys are only
        // dropped when the project is saved again.
        let mut project = Project::new();
        for (key, value) in [
            (
                "ocs.report.installer",
                serde_json::json!("Example Installer Ltd"),
            ),
            ("ocs.report.installer_street", serde_json::json!("Street 1")),
            ("ocs.report.installer_city", serde_json::json!("11111 City")),
            ("ocs.report.favourable", serde_json::json!(true)),
            ("ocs.report.unfavourable", serde_json::json!(false)),
            ("ocs.report.vorgabe", serde_json::json!("pump")),
            ("ocs.report.floor", serde_json::json!("2")),
            ("ocs.report.area_no", serde_json::json!("Halle 1")),
        ] {
            project.legacy.insert(key.to_string(), value);
        }
        let json = project.to_json().expect("serialize");
        let mut loaded = Project::from_json(&json).expect("old record loads");
        assert_eq!(loaded.header.installer_name, "Example Installer Ltd");
        assert_eq!(loaded.header.installer_street, "Street 1");
        assert_eq!(loaded.header.installer_city, "11111 City");
        assert_eq!(
            loaded.header.active_area_favourability,
            AreaFavourability::MostFavourable,
            "the cover tick boxes migrate into the active-area choice"
        );
        assert_eq!(loaded.header.report_floor, "2");
        assert_eq!(loaded.header.report_area_number, "Halle 1");

        loaded.remove_legacy_cover_keys();
        assert!(LEGACY_COVER_KEYS
            .iter()
            .all(|key| !loaded.legacy.contains_key(*key)));
        // The typed values survive the removal and a JSON round trip.
        let back = Project::from_json(&loaded.to_json().expect("serialize")).expect("parse");
        assert_eq!(back.header, loaded.header);
    }
}
