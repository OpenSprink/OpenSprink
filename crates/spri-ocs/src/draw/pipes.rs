//! Pipe drawing (`SPRI_PIPE`, `SPRI_BRANCH`) and conversion (`SPRI_CONVERT`).
//!
//! Design §2.3: one `LINE` per hydraulic segment, a fresh [`PipeId`] and a
//! `role/dn/series` XDATA stamp per line, one undo step per run.

use crate::i18n::{t, tf};
use crate::units::{number_control as unit_number_control, unit_label, Quantity, Units};
use std::collections::{BTreeMap, HashMap};

use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogRow, DialogValue};
use ocs_plugin_api::host::acadrust::entities::Line;
use ocs_plugin_api::host::acadrust::types::Vector3;
use ocs_plugin_api::host::{
    CommandStep, Handle, HostApi, InteractiveCommand, InteractiveInputKind, PreviewWire,
};
use spri_model::{FittingCount, FittingKind, GeometrySource, Length, PipeId, PipeRole};

use super::DrawError;
use crate::dialog_values::{choice_index, number, number_si};
use crate::persist::{write_stamp, EntityStamp, PipeStamp, StampedEntity};

/// Selected pipe properties for a run (Rohreigenschaften).
#[derive(Debug, Clone, PartialEq)]
pub struct PipeParams {
    /// Pipe role (Rohrtyp).
    pub role: PipeRole,
    /// Nominal diameter in millimetres (`DN`).
    pub dn_mm: i32,
    /// Catalog series/material id (`series`).
    pub series: String,
    /// Absolute roughness ε for Darcy–Weisbach in millimetres.
    ///
    /// `None` = the project default (`ProjectHeader::effective_default_roughness`,
    /// stored in the stamp's `eps` extra only when overridden). The draw/edit
    /// dialog offers preset materials plus a custom value.
    pub roughness_mm: Option<f64>,
    /// Hazen–Williams C of the pipe material; `None` = the project default C.
    pub c_factor: Option<f64>,
    /// Pipe number (Nummer), free text; empty = automatic numbering.
    pub number: String,
    /// Sub-number within the branch (Unternummer), free text.
    pub sub_number: String,
    /// Free-text remark (Bemerkungen).
    pub remark: String,
}

/// Material roughness presets in dialog order: `(label, ε in mm)`.
///
/// Sources: VdS CEA 4001 F-12 `k` = 0.5 mm steel / 0.05 mm stainless;
/// NFPA 13 Table 9.2.2(a) copper/copper-nickel 0.0015 mm, stainless drawn
/// tubing 0.0009 mm, stainless pipe/wrought iron 0.0451 mm; galvanised steel
/// 0.15 mm and plastic (PVC/PE) 0.007 mm are upper bound values from common
/// manufacturer tables. CPVC is grouped with the
/// smooth thermoplastics (0.0015 mm, NFPA 13 Table A.27.2.4.8.2).
pub const ROUGHNESS_MATERIALS: &[(&str, f64)] = &[
    ("pipes.material.project_default", 0.0),
    ("pipes.material.steel", 0.5),
    ("pipes.material.stainless_steel", 0.05),
    ("pipes.material.galvanised", 0.15),
    ("pipes.material.copper", 0.0015),
    ("pipes.material.stainless_pipe", 0.0451),
    ("pipes.material.plastic", 0.0015),
    ("pipes.material.concrete", 1.0),
    ("pipes.material.custom", 0.0),
];

/// Pipe materials for Hazen–Williams: (label, C for VdS/CEA 4001, C for NFPA 13/FM).
///
/// CEA 4001 Table 13.3 and NFPA 13 (2022) Table 28.2.4.8.1, wet systems (NFPA gives 100 for
/// black and galvanised steel in dry and pre-action systems: choose "custom" there).
pub const HW_MATERIALS: &[(&str, f64, f64)] = &[
    ("pipes.material.project_default", 0.0, 0.0),
    ("pipes.material.steel", 120.0, 120.0),
    ("pipes.material.galvanised", 120.0, 120.0),
    ("pipes.material.stainless_steel", 140.0, 150.0),
    ("pipes.material.copper", 140.0, 150.0),
    ("pipes.material.plastic", 140.0, 150.0),
    ("pipes.material.ductile_lined", 130.0, 140.0),
    ("pipes.material.ductile", 110.0, 100.0),
    ("pipes.material.cast_iron", 100.0, 100.0),
    ("pipes.material.custom", 0.0, 0.0),
];

/// Dialog index of the "custom C" entry in [`HW_MATERIALS`].
const HW_CUSTOM_INDEX: usize = HW_MATERIALS.len() - 1;

/// C of material `index` for the project's standard.
fn hw_material_c(index: usize) -> Option<f64> {
    let (_, settings) = crate::setup::current_state();
    let nfpa = !matches!(settings.standard, crate::setup::dialog::Standard::Vds);
    HW_MATERIALS
        .get(index)
        .map(|(_, vds, nfpa_c)| if nfpa { *nfpa_c } else { *vds })
        .filter(|value| *value > 0.0)
}

/// The pipe-material row: material (sets C) and the Hazen–Williams C itself.
pub(crate) fn hw_material_row(current: Option<f64>, default_c: f64) -> DialogRow {
    let index = match current {
        None => 0,
        Some(c) => (1..HW_CUSTOM_INDEX)
            .find(|index| hw_material_c(*index).is_some_and(|value| (value - c).abs() < 1e-9))
            .unwrap_or(HW_CUSTOM_INDEX),
    };
    DialogRow::new(vec![
        DialogControl::Choice {
            id: "hwmat".to_string(),
            label: t("pipes.material_c").to_string(),
            options: HW_MATERIALS
                .iter()
                .map(|(label, _, _)| t(label).to_string())
                .collect(),
            default_index: index,
        },
        DialogControl::Number {
            id: "c".to_string(),
            label: t("dedit.hazen_williams_c").to_string(),
            default: current.unwrap_or(default_c),
            min: Some(1.0),
            max: None,
            step: Some(1.0),
        },
    ])
}

/// C from the material row: a preset's C, the typed C for "custom", `None` for the project
/// default; `current` when the row is absent.
pub(crate) fn hw_c_from_values(
    values: &HashMap<String, DialogValue>,
    current: Option<f64>,
) -> Option<f64> {
    let typed = number(values, "c").filter(|value| value.is_finite() && *value > 0.0);
    match choice_index(values, "hwmat") {
        Some(0) => None,
        Some(HW_CUSTOM_INDEX) => typed.or(current),
        Some(index) => hw_material_c(index).or(current),
        None => typed.or(current),
    }
}

/// Dialog index of the "custom ε" entry in [`ROUGHNESS_MATERIALS`].
const ROUGHNESS_CUSTOM_INDEX: usize = ROUGHNESS_MATERIALS.len() - 1;

impl Default for PipeParams {
    fn default() -> Self {
        Self {
            role: PipeRole::Strangrohr,
            dn_mm: 50,
            series: "DIN".to_string(),
            roughness_mm: None,
            c_factor: None,
            number: String::new(),
            sub_number: String::new(),
            remark: String::new(),
        }
    }
}

impl PipeParams {
    /// Parse a role token: a single legacy letter (`R`, `V`, `H`, `F`, `Z`) or a
    /// German/English name.
    pub fn parse_role(token: &str) -> Option<PipeRole> {
        let upper = token.trim().to_ascii_uppercase();
        if upper.chars().count() == 1 {
            let role = PipeRole::from_legacy_letter(upper.chars().next()?);
            if role != PipeRole::Other(' ') {
                return Some(role);
            }
        }
        match token.trim().to_ascii_lowercase().as_str() {
            "strangrohr" | "branch" | "branchline" | "strang" => Some(PipeRole::Strangrohr),
            "verteilerleitung" | "verteiler" | "distribution" | "main-distribution" => {
                Some(PipeRole::Verteilerleitung)
            }
            "hauptverteilerleitung" | "hauptleitung" | "main" | "main-pipe" => {
                Some(PipeRole::Hauptverteilerleitung)
            }
            "fallsteigrohr" | "fallrohr" | "steigrohr" | "riser" | "drop" | "fall" => {
                Some(PipeRole::FallSteigrohr)
            }
            "zuleitung" | "supply" | "feed" | "supply-pipe" => Some(PipeRole::Zuleitung),
            _ => None,
        }
    }

    /// The drawing layer for this role (`SPRI-PIPE-R`…).
    pub fn layer(&self) -> &'static str {
        role_layer(self.role)
    }
}

/// Drawing layer for a role (design §2.2).
pub fn role_layer(role: PipeRole) -> &'static str {
    match role {
        PipeRole::Strangrohr => "SPRI-PIPE-R",
        PipeRole::Verteilerleitung => "SPRI-PIPE-V",
        PipeRole::Hauptverteilerleitung => "SPRI-PIPE-H",
        PipeRole::FallSteigrohr => "SPRI-PIPE-F",
        PipeRole::Zuleitung => "SPRI-PIPE-Z",
        PipeRole::Other(_) => "SPRI-PIPE-R",
    }
}

/// Role choices in dialog order (label = catalog key).
pub const ROLE_CHOICES: &[(PipeRole, &str)] = &[
    (PipeRole::Strangrohr, "pipes.role.strangrohr"),
    (PipeRole::Verteilerleitung, "pipes.role.verteilerleitung"),
    (
        PipeRole::Hauptverteilerleitung,
        "pipes.role.hauptverteilerleitung",
    ),
    (PipeRole::FallSteigrohr, "pipes.role.fall_steigrohr"),
    (PipeRole::Zuleitung, "pipes.role.zuleitung"),
];

/// Position of `role` in [`ROLE_CHOICES`].
pub fn role_index(role: PipeRole) -> usize {
    ROLE_CHOICES
        .iter()
        .position(|(candidate, _)| *candidate == role)
        .unwrap_or(0)
}

/// Fitting choice at one pipe end (Formstück am Anfang/Ende).
///
/// A pipe has one fitting choice per end (Formstücke, keys `FormAnf`/`FormEnd`);
/// the model stores only aggregate
/// counts, so a pipe is rebuilt from these two choices plus the Sonderlänge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FittingChoice {
    /// Fitting kind, or `None` for "no fitting" (Kein Formstück).
    pub kind: Option<FittingKind>,
    /// How many of this fitting are installed at that end.
    pub count: u32,
}

impl Default for FittingChoice {
    fn default() -> Self {
        Self {
            kind: None,
            count: 1,
        }
    }
}

impl FittingChoice {
    /// A choice with `kind` and `count`.
    pub fn new(kind: FittingKind, count: u32) -> Self {
        Self {
            kind: Some(kind),
            count,
        }
    }

    /// `true` when no fitting is installed (count ignored).
    pub fn is_none(self) -> bool {
        self.kind.is_none() || self.count == 0
    }
}

/// Fittings and special length stored on one pipe (Formstücke + Sonderlänge).
///
/// Persisted in the pipe stamp's `extra` map with these keys:
/// `fstart`, `fstart_n`, `fend`, `fend_n`, `zlaenge` (m), `aequi`
/// (equivalent-length table id). Old drawings lack them; every reader uses a
/// default.
#[derive(Debug, Clone, PartialEq)]
pub struct PipeFittings {
    /// Fitting at the pipe's start point (Anfangspunkt).
    pub start: FittingChoice,
    /// Fitting at the pipe's end point (Endpunkt).
    pub end: FittingChoice,
    /// Extra equivalent length in metres (Sonderlänge / Zusatzlänge).
    pub extra_equivalent_m: f64,
    /// Equivalent-length table id (`AEQUIVAL.dat` / project `DurchmTab`).
    pub table_id: Option<i32>,
    /// Derive bends/tees/crosses automatically from the drawn geometry
    /// (Formstücke automatisch). Default on; `false` = manual only.
    pub automatic: bool,
    /// User-defined fittings with manual equivalent lengths.
    pub custom: Vec<spri_model::CustomFitting>,
    /// Equivalent length per reducer on this pipe, metres; `0` = project
    /// default (`ProjectHeader::reducer_equivalent_length_m`).
    pub reducer_equivalent_m: f64,
}

impl Default for PipeFittings {
    fn default() -> Self {
        Self {
            start: FittingChoice::default(),
            end: FittingChoice::default(),
            extra_equivalent_m: 0.0,
            table_id: None,
            automatic: true,
            custom: Vec::new(),
            reducer_equivalent_m: 0.0,
        }
    }
}

impl PipeFittings {
    /// `true` when neither end has a fitting, the Sonderlänge is zero **and**
    /// automatic fittings are on (a switched-off automatic flag is data too).
    pub fn is_empty(&self) -> bool {
        self.automatic
            && self.start.is_none()
            && self.end.is_none()
            && self.extra_equivalent_m == 0.0
            && self.custom.is_empty()
            && self.reducer_equivalent_m == 0.0
    }

    /// The aggregate counts the hydraulic model expects
    /// (`Pipe::fittings`, `spri-model`).
    pub fn counts(&self) -> Vec<FittingCount> {
        let mut totals: BTreeMap<FittingKind, u32> = BTreeMap::new();
        for choice in [self.start, self.end] {
            match (choice.kind, choice.count) {
                (Some(kind), count) if count > 0 => {
                    *totals.entry(kind).or_default() += count;
                }
                _ => {}
            }
        }
        FITTING_ORDER
            .iter()
            .filter_map(|kind| {
                totals
                    .get(kind)
                    .map(|count| FittingCount::new(*kind, *count))
            })
            .collect()
    }

    /// Equivalent length in metres from the selected catalog table for the
    /// current pipe, plus the Sonderlänge — exactly as the solver prices it.
    ///
    /// Calls [`spri_calc::pipe_hydraulic_length`] with the calculation's
    /// options, so the dialog preview cannot drift from the hydraulic run.
    /// `None` when a fitting has no price for the DN.
    pub fn total_equivalent_length_m(
        &self,
        project: &spri_model::Project,
        options: &spri_calc::CalcOptions,
        params: &PipeParams,
    ) -> Option<f64> {
        // The project copy is the calculation source. The dialog preview may
        // run before a table has been chosen; in that case only, build a
        // temporary copy from the dialog's explicit table id.
        let mut preview = project.clone();
        if preview.tables.equivalent_length.is_none() {
            preview.tables.set_equivalent_table(
                spri_catalog::project_tables::from_equivalent_table(
                    &equivalent_table(self.table_id),
                    spri_model::TableSource::Manual {
                        note: "pipe dialog preview".to_string(),
                    },
                    "dialog",
                    "pipe dialog",
                ),
            );
        }
        let mut pipe = spri_model::Pipe::new(
            PipeId::new(),
            "",
            spri_model::NodeId::new(),
            spri_model::NodeId::new(),
            params.role,
        );
        pipe.nominal_dn = params.dn_mm;
        pipe.length = Length::zero();
        pipe.fittings = self.counts();
        pipe.extra_equivalent_length = Length::from_m(self.extra_equivalent_m);
        pipe.custom_fittings = self.custom.clone();
        pipe.reducer_equivalent_length = Length::from_m(self.reducer_equivalent_m);
        pipe.material = Some(params.series.clone());
        spri_calc::pipe_hydraulic_length(&preview, &preview.tables, options, &pipe)
            .ok()
            .map(|lengths| lengths.equivalent_m)
    }
}

/// Clean a custom-fitting name for the `,`/`:`-separated encodings while
/// keeping spaces readable.
fn sanitize_custom_name(name: &str) -> String {
    name.replace([',', ':', ';', '|', '\t', '\n'], "_")
}

/// Encode custom fittings for the dialog text field in display units:
/// `name:count:length, name:count:length`.
pub fn encode_custom_display(fittings: &[spri_model::CustomFitting], units: Units) -> String {
    fittings
        .iter()
        .map(|fitting| {
            format!(
                "{}:{}:{}",
                sanitize_custom_name(&fitting.name),
                fitting.count,
                units.format_value(Quantity::Length, fitting.equivalent_length.m(), 3)
            )
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// Parse the dialog's custom-fitting text (lengths in display units).
pub fn parse_custom_display(text: &str, units: Units) -> Vec<spri_model::CustomFitting> {
    text.split(',')
        .filter_map(|entry| {
            let mut parts = entry.trim().split(':');
            let name = parts.next()?.trim();
            let count = parts.next()?.trim().parse::<u32>().ok()?;
            let length = parts.next()?.trim().parse::<f64>().ok()?;
            if name.is_empty() || !length.is_finite() || length < 0.0 {
                return None;
            }
            Some(spri_model::CustomFitting::new(
                name,
                count,
                Length::from_m(units.from_display(Quantity::Length, length)),
            ))
        })
        .collect()
}

/// Encode custom fittings for the stamp/apply payload in SI metres.
pub(crate) fn encode_custom_si(fittings: &[spri_model::CustomFitting]) -> String {
    fittings
        .iter()
        .map(|fitting| {
            format!(
                "{}:{}:{:.6}",
                sanitize_custom_name(&fitting.name),
                fitting.count,
                fitting.equivalent_length.m()
            )
        })
        .collect::<Vec<_>>()
        .join(",")
}

/// Parse the stamp/apply payload custom fittings (SI metres).
fn parse_custom_si(text: &str) -> Vec<spri_model::CustomFitting> {
    text.split(',')
        .filter_map(|entry| {
            let mut parts = entry.trim().split(':');
            let name = parts.next()?.trim();
            let count = parts.next()?.trim().parse::<u32>().ok()?;
            let length = parts.next()?.trim().parse::<f64>().ok()?;
            if name.is_empty() || !length.is_finite() || length < 0.0 {
                return None;
            }
            Some(spri_model::CustomFitting::new(
                name,
                count,
                Length::from_m(length),
            ))
        })
        .collect()
}

/// Fitting kinds offered by the dialog, in dialog order (B/T/W/S/K/V/O).
///
/// A pipe end offers none/elbow/bend/tee; the model
/// also carries gate, check, valve and "other" (`FittingKind`), which the
/// pipe data dialog exposes in its valve column.
pub const FITTING_ORDER: [FittingKind; 8] = [
    FittingKind::Bogen,
    FittingKind::Bogen45,
    FittingKind::TStueck,
    FittingKind::Winkel,
    FittingKind::Schieber,
    FittingKind::Klappe,
    FittingKind::Ventil,
    FittingKind::Sonstiges,
];

/// Dialog choices: "no fitting" first, then the fitting kinds the pipe
/// dialog offers.
///
/// The 45° elbow is only offered when the selected pipe variant has a 45°
/// column ([`fitting_choices`]); [`FITTING_CHOICES`] keeps it in the static
/// order so dialog indices stay stable for the standard EN/NFPA tables.
pub const FITTING_CHOICES: &[(Option<FittingKind>, &str)] = &[
    (None, "pipes.fitting.none"),
    (Some(FittingKind::Bogen), "pipes.fitting.bogen"),
    (Some(FittingKind::Bogen45), "pipes.fitting.bogen45"),
    (Some(FittingKind::TStueck), "pipes.fitting.tee"),
    (Some(FittingKind::Winkel), "pipes.fitting.elbow"),
];

/// Fitting choices for `params`: none/elbow/bend/tee plus the 45° elbow when
/// the pipe's standard variant has a 45° column (NFPA 13 Table 28.2.3.1.1,
/// EN 10255/10217).
pub fn fitting_choices(params: &PipeParams) -> Vec<(Option<FittingKind>, &'static str)> {
    let mut choices = FITTING_CHOICES.to_vec();
    if !has_45_degree_column(params) {
        choices.retain(|(kind, _)| *kind != Some(FittingKind::Bogen45));
    }
    choices
}

/// Whether the selected pipe variant carries a 45° equivalent-length value.
fn has_45_degree_column(params: &PipeParams) -> bool {
    let (header, settings) = crate::setup::current_state();
    let variants =
        spri_catalog::pipe_standard_variants(settings.standard.label(), &header.pipe_standard);
    let series = spri_catalog::canonical_series_id(settings.standard.label(), &params.series);
    let variant = series
        .and_then(|id| variants.iter().find(|variant| variant.id == id))
        .or_else(|| variants.first());
    variant
        .and_then(|variant| variant.row(params.dn_mm))
        .is_some_and(|row| row.elbow45_m > 0.0)
}

/// Position of a fitting choice in [`fitting_choices`] for `params`.
pub fn fitting_choice_index(kind: Option<FittingKind>, params: &PipeParams) -> usize {
    fitting_choices(params)
        .iter()
        .position(|(candidate, _)| *candidate == kind)
        .unwrap_or(0)
}

/// Available equivalent-length tables (`AEQUIVAL.dat` records).
///
/// The built-in catalog currently ships one table; the dialog
/// still carries the project choice (`DurchmTab`).
pub fn equivalent_table_choices() -> Vec<(i32, String)> {
    spri_catalog::default_table_file()
        .tables
        .iter()
        .map(|table| (table.id, table.name.clone()))
        .collect()
}

fn equivalent_table(table_id: Option<i32>) -> spri_catalog::EquivalentLengthTable {
    let tables = spri_catalog::default_table_file().tables;
    table_id
        .and_then(|id| tables.into_iter().find(|table| table.id == id))
        .unwrap_or_else(spri_catalog::default_equivalent_table)
}

/// Build the pipe settings dialog (Rohreinstellungen) from the last values.
pub fn pipe_dialog(current: &PipeParams) -> DialogDef {
    pipe_dialog_in(crate::units::current(), current)
}

/// [`pipe_dialog`] in explicit display `units`.
pub fn pipe_dialog_in(units: Units, current: &PipeParams) -> DialogDef {
    DialogDef::new(t("pipes.pipe"))
        .width(420.0)
        .with_control(DialogControl::Choice {
            id: "role".to_string(),
            label: t("pipes.role").to_string(),
            options: ROLE_CHOICES
                .iter()
                .map(|(_, label)| t(label).to_string())
                .collect(),
            default_index: role_index(current.role),
        })
        .with_control(crate::dialog_values::dn_choice(
            "dn",
            t("pipes.nominal_diameter").to_string(),
            units,
            current.dn_mm,
        ))
        .with_control(DialogControl::Choice {
            id: "series".to_string(),
            label: t("pipes.pipe_series").to_string(),
            options: variant_choices(),
            default_index: variant_index(current),
        })
        .with_row(DialogRow::new(vec![
            DialogControl::Text {
                id: "pnum".to_string(),
                label: t("pipes.pipe_number").to_string(),
                default: current.number.clone(),
            },
            DialogControl::Text {
                id: "psub".to_string(),
                label: t("pipes.sub_number").to_string(),
                default: current.sub_number.clone(),
            },
        ]))
        .with_control(DialogControl::Text {
            id: "premark".to_string(),
            label: t("pipes.remark").to_string(),
            default: current.remark.clone(),
        })
        .with_row(DialogRow::new(vec![
            DialogControl::Choice {
                id: "material".to_string(),
                label: t("pipes.roughness_material_darcy").to_string(),
                options: ROUGHNESS_MATERIALS
                    .iter()
                    .map(|(label, _)| t(label).to_string())
                    .collect(),
                default_index: roughness_choice_index(current.roughness_mm),
            },
            DialogControl::Number {
                id: "roughness".to_string(),
                label: unit_label("pipes.roughness_mm", units, Quantity::Diameter),
                default: units.to_display(Quantity::Diameter, current.roughness_mm.unwrap_or(0.0)),
                min: units.to_display_opt(Quantity::Diameter, Some(0.0)),
                max: units.to_display_opt(Quantity::Diameter, None),
                step: Some(0.0001),
            },
        ]))
        .with_row(hw_material_row(
            current.c_factor,
            crate::setup::current_state().0.c_value_default,
        ))
}

/// Dialog index for a stored roughness: the matching preset, the project
/// default for `None`, or the custom entry.
fn roughness_choice_index(roughness_mm: Option<f64>) -> usize {
    let Some(value) = roughness_mm.filter(|value| value.is_finite() && *value > 0.0) else {
        return 0;
    };
    ROUGHNESS_MATERIALS
        .iter()
        .position(|(_, preset)| *preset > 0.0 && (*preset - value).abs() < 1e-9)
        .unwrap_or(ROUGHNESS_CUSTOM_INDEX)
}

/// Pipe dialog plus the fitting block (Formstücke) and Sonderlänge.
///
/// Uses the same controls as [`pipe_dialog`] and appends one row per pipe end,
/// the special length, the equivalent-length table choice and a
/// read-only total equivalent length for the current DN.
pub fn pipe_dialog_with_fittings(
    current: &PipeParams,
    fittings: &PipeFittings,
    project: Option<&spri_model::Project>,
) -> DialogDef {
    let units = crate::units::current();
    let fallback = spri_model::Project::new();
    let project = project.unwrap_or(&fallback);
    let options = crate::calc::calc_options_live(project);
    let total = fittings.total_equivalent_length_m(project, &options, current);
    let total_text = match total {
        Some(m) => tf(
            "pipes.total_equivalent_length_m",
            &[("m", &format!("{:.3}", m))],
        ),
        None => tf(
            "pipes.total_equivalent_length_dn_is",
            &[("dn_mm", &current.dn_mm)],
        ),
    };
    let tables = equivalent_table_choices();
    let table_index = fittings
        .table_id
        .and_then(|id| tables.iter().position(|(table, _)| *table == id))
        .unwrap_or(0);
    let labels: Vec<String> = fitting_choices(current)
        .iter()
        .map(|(_, label)| t(label).to_string())
        .collect();

    pipe_dialog_in(units, current)
        .width(620.0)
        .with_row(DialogRow::new(vec![
            DialogControl::Choice {
                id: "fstart_kind".to_string(),
                label: t("pipes.start_fitting").to_string(),
                options: labels.clone(),
                default_index: fitting_choice_index(fittings.start.kind, current),
            },
            DialogControl::Number {
                id: "fstart_n".to_string(),
                label: t("pipes.count").to_string(),
                default: f64::from(fittings.start.count.max(1)),
                min: Some(0.0),
                max: Some(9999.0),
                step: Some(1.0),
            },
        ]))
        .with_row(DialogRow::new(vec![
            DialogControl::Choice {
                id: "fend_kind".to_string(),
                label: t("pipes.end_fitting").to_string(),
                options: labels,
                default_index: fitting_choice_index(fittings.end.kind, current),
            },
            DialogControl::Number {
                id: "fend_n".to_string(),
                label: t("pipes.count").to_string(),
                default: f64::from(fittings.end.count.max(1)),
                min: Some(0.0),
                max: Some(9999.0),
                step: Some(1.0),
            },
        ]))
        .with_row(DialogRow::new(vec![
            DialogControl::Number {
                id: "zlaenge".to_string(),
                label: unit_label("pipes.special_length_m", units, Quantity::Length),
                default: units.to_display(Quantity::Length, fittings.extra_equivalent_m),
                min: units.to_display_opt(Quantity::Length, Some(0.0)),
                max: units.to_display_opt(Quantity::Length, None),
                step: Some(0.1),
            },
            DialogControl::Choice {
                id: "aequi".to_string(),
                label: t("pipes.equivalent_length_table").to_string(),
                options: tables.into_iter().map(|(_, name)| name).collect(),
                default_index: table_index,
            },
        ]))
        .with_control(DialogControl::Text {
            id: "cfittings".to_string(),
            label: t("pipes.custom_fittings_name_count_length").to_string(),
            default: encode_custom_display(&fittings.custom, units),
        })
        .with_row(DialogRow::new(vec![
            DialogControl::Checkbox {
                id: "fauto".to_string(),
                label: t("pipes.automatic_fittings_from_geometry").to_string(),
                default: fittings.automatic,
            },
            unit_number_control(
                units,
                Quantity::Length,
                "reducer_eq",
                unit_label("pipes.reducer_equivalent_length_m", units, Quantity::Length),
                fittings.reducer_equivalent_m,
                Some(0.0),
            ),
        ]))
        .with_control(DialogControl::InfoText {
            text: total_text,
            align_h: None,
        })
}

/// Parse the fitting fields of a submitted pipe dialog; missing fields keep
/// their current value.
pub fn pipe_fittings_from_values(
    values: &HashMap<String, DialogValue>,
    current: &PipeFittings,
    params: &PipeParams,
) -> PipeFittings {
    let units = crate::units::current();
    let start =
        fitting_choice_from_values(values, "fstart_kind", "fstart_n", current.start, params);
    let end = fitting_choice_from_values(values, "fend_kind", "fend_n", current.end, params);
    let extra_equivalent_m = number_si(values, "zlaenge", units, Quantity::Length)
        .filter(|value| value.is_finite() && *value >= 0.0)
        .unwrap_or(current.extra_equivalent_m);
    let tables = equivalent_table_choices();
    let table_id = choice_index(values, "aequi")
        .and_then(|index| tables.get(index).map(|(id, _)| *id))
        .or(current.table_id);
    let automatic = crate::dialog_values::flag(values, "fauto").unwrap_or(current.automatic);
    let custom = crate::dialog_values::text(values, "cfittings")
        .map(|text| parse_custom_display(&text, units))
        .unwrap_or_else(|| current.custom.clone());
    let reducer_equivalent_m = number_si(values, "reducer_eq", units, Quantity::Length)
        .filter(|value| value.is_finite() && *value >= 0.0)
        .unwrap_or(current.reducer_equivalent_m);
    PipeFittings {
        start,
        end,
        extra_equivalent_m,
        table_id,
        automatic,
        custom,
        reducer_equivalent_m,
    }
}

fn fitting_choice_from_values(
    values: &HashMap<String, DialogValue>,
    kind_id: &str,
    count_id: &str,
    current: FittingChoice,
    params: &PipeParams,
) -> FittingChoice {
    let kind = choice_index(values, kind_id)
        .and_then(|index| fitting_choices(params).get(index).map(|(kind, _)| *kind))
        .unwrap_or(current.kind);
    let count = number(values, count_id)
        .filter(|value| value.is_finite())
        .map(|value| value.max(0.0).round() as u32)
        .unwrap_or(current.count);
    FittingChoice { kind, count }
}

/// Selectable pipe-size variants of the project standard.
pub(crate) fn variant_choices() -> Vec<String> {
    let (header, settings) = crate::setup::current_state();
    spri_catalog::pipe_standard_variants(settings.standard.label(), &header.pipe_standard)
        .into_iter()
        .map(|variant| variant.label.to_string())
        .collect()
}

/// Arm-over pipe standard dropdown: "project default" first, then the project's variants.
pub(crate) fn arm_series_control(id: &str, label: String, current: &str) -> DialogControl {
    let (header, settings) = crate::setup::current_state();
    let variants =
        spri_catalog::pipe_standard_variants(settings.standard.label(), &header.pipe_standard);
    let mut options = vec![t("symbols.armover_series_default").to_string()];
    options.extend(variants.iter().map(|variant| variant.label.to_string()));
    let canonical = spri_catalog::canonical_series_id(settings.standard.label(), current);
    let default_index = canonical
        .and_then(|id| variants.iter().position(|variant| variant.id == id))
        .map_or(0, |index| index + 1);
    DialogControl::Choice {
        id: id.to_string(),
        label,
        options,
        default_index,
    }
}

/// The series id chosen in [`arm_series_control`] (`""` = project default).
pub(crate) fn arm_series_value(values: &HashMap<String, DialogValue>, id: &str) -> Option<String> {
    let Some(DialogValue::Choice { index, .. }) = values.get(id) else {
        return None;
    };
    if *index == 0 {
        return Some(String::new());
    }
    let (header, settings) = crate::setup::current_state();
    spri_catalog::pipe_standard_variants(settings.standard.label(), &header.pipe_standard)
        .get(index - 1)
        .map(|variant| variant.id.to_string())
}

/// Dialog index of `current.series` among the variants.
fn variant_index(current: &PipeParams) -> usize {
    let (header, settings) = crate::setup::current_state();
    let variants =
        spri_catalog::pipe_standard_variants(settings.standard.label(), &header.pipe_standard);
    let series = spri_catalog::canonical_series_id(settings.standard.label(), &current.series);
    series
        .and_then(|id| variants.iter().position(|variant| variant.id == id))
        .unwrap_or(0)
}

/// Read the variant id from the dialog (Choice) or a legacy text value.
fn series_from_values(values: &HashMap<String, DialogValue>, current: &PipeParams) -> String {
    let (header, settings) = crate::setup::current_state();
    let variants =
        spri_catalog::pipe_standard_variants(settings.standard.label(), &header.pipe_standard);
    match values.get("series") {
        Some(DialogValue::Choice { index, .. }) => variants
            .get(*index)
            .map(|variant| variant.id.to_string())
            .unwrap_or_else(|| current.series.clone()),
        Some(DialogValue::Text(text)) if !text.trim().is_empty() => {
            // Migrate legacy stamp text such as a dialog label, `DIN` or
            // `DN32G` to the catalog id. Try the raw text
            // first: a label contains spaces that `sanitize` would replace.
            if let Some(id) =
                spri_catalog::canonical_series_id(settings.standard.label(), text.trim())
            {
                return id.to_string();
            }
            let text = sanitize(text);
            if let Some(id) = spri_catalog::canonical_series_id(settings.standard.label(), &text) {
                return id.to_string();
            }
            variants
                .iter()
                .find(|variant| {
                    variant
                        .dn_label(32)
                        .to_ascii_lowercase()
                        .contains(&text.to_ascii_lowercase())
                })
                .map(|variant| variant.id.to_string())
                .unwrap_or(text)
        }
        _ => current.series.clone(),
    }
}

/// Apply a submitted pipe dialog to `current`; missing fields keep their value.
pub fn pipe_params_from_values(
    values: &HashMap<String, DialogValue>,
    current: &PipeParams,
) -> PipeParams {
    pipe_params_from_values_in(crate::units::current(), values, current)
}

/// [`pipe_params_from_values`] for a dialog shown in explicit `units`.
pub fn pipe_params_from_values_in(
    units: Units,
    values: &HashMap<String, DialogValue>,
    current: &PipeParams,
) -> PipeParams {
    let role = choice_index(values, "role")
        .and_then(|index| ROLE_CHOICES.get(index).map(|(role, _)| *role))
        .unwrap_or(current.role);
    let dn_mm = crate::dialog_values::dn_value(values, "dn", units).unwrap_or(current.dn_mm);
    let series = series_from_values(values, current);
    let roughness_mm = match choice_index(values, "material") {
        Some(0) => None,
        Some(ROUGHNESS_CUSTOM_INDEX) => number_si(values, "roughness", units, Quantity::Diameter)
            .filter(|value| value.is_finite() && *value > 0.0)
            .or(current.roughness_mm),
        Some(index) => ROUGHNESS_MATERIALS
            .get(index)
            .map(|(_, epsilon)| *epsilon)
            .filter(|value| *value > 0.0)
            .or(current.roughness_mm),
        None => current.roughness_mm,
    };
    PipeParams {
        role,
        dn_mm,
        series,
        roughness_mm,
        c_factor: hw_c_from_values(values, current.c_factor),
        number: crate::dialog_values::text(values, "pnum")
            .unwrap_or_else(|| current.number.clone()),
        sub_number: crate::dialog_values::text(values, "psub")
            .unwrap_or_else(|| current.sub_number.clone()),
        remark: crate::dialog_values::text(values, "premark")
            .unwrap_or_else(|| current.remark.clone()),
    }
}

/// Interactive pipe-run command.
///
/// Collects the run's points and finishes with
/// `SPRI_PIPE_APPLY role|dn|series|x,y,z|…`.
pub struct PipeCommand {
    params: PipeParams,
    /// Fittings and Sonderlänge chosen in the dialog.
    fittings: PipeFittings,
    points: Vec<[f64; 3]>,
    /// The settings dialog is still pending (modal_dialog/on_dialog_response).
    dialog_pending: bool,
    /// Role forced by `SPRI_BRANCH`, re-applied after a dialog submit.
    forced_role: Option<PipeRole>,
    /// Stored project record, for the dialog's solver-matched equivalent
    /// length. `None` = no record yet.
    project: Option<spri_model::Project>,
    /// `E` was typed: the next input is the elevation change.
    awaiting_elevation: bool,
    /// Last cursor position, the direction of a typed distance.
    cursor: Option<[f64; 3]>,
    /// Drawing units per metre (elevation changes are typed in display units).
    units_per_metre: f64,
    /// Started after a drawn segment: its start point is that segment's end.
    continues_run: bool,
}

impl PipeCommand {
    /// New command for `params`, picking immediately (no dialog).
    pub fn new(params: PipeParams) -> Self {
        Self {
            params,
            fittings: PipeFittings::default(),
            points: Vec::new(),
            dialog_pending: false,
            forced_role: None,
            project: None,
            awaiting_elevation: false,
            cursor: None,
            units_per_metre: 1.0,
            continues_run: false,
        }
    }

    /// New command that shows its settings dialog before picking points.
    pub fn new_with_dialog(params: PipeParams, forced_role: Option<PipeRole>) -> Self {
        Self {
            params,
            fittings: PipeFittings::default(),
            points: Vec::new(),
            dialog_pending: true,
            forced_role,
            project: None,
            awaiting_elevation: false,
            cursor: None,
            units_per_metre: 1.0,
            continues_run: false,
        }
    }

    /// Continue a run from `start` with the same data and no dialog (after a segment was
    /// committed or undone).
    pub fn continuing(params: PipeParams, fittings: PipeFittings, start: [f64; 3]) -> Self {
        Self {
            params,
            fittings,
            points: vec![start],
            dialog_pending: false,
            forced_role: None,
            project: None,
            awaiting_elevation: false,
            cursor: None,
            units_per_metre: 1.0,
            continues_run: true,
        }
    }

    /// Drawing units per metre, for the typed elevation change (`E`).
    pub fn with_units_per_metre(mut self, units_per_metre: f64) -> Self {
        if units_per_metre.is_finite() && units_per_metre > 0.0 {
            self.units_per_metre = units_per_metre;
        }
        self
    }

    /// A typed option letter: `U` steps back one point, `E` asks for an elevation change.
    fn on_option(&mut self, text: &str) -> CommandStep {
        match text.to_ascii_uppercase().as_str() {
            "U" | "UNDO" | "Z" => crate::command_line::dispatch("SPRI_PIPE_UNDO"),
            "E" | "ELEVATION" | "H" | "HOEHE" | "HÖHE" => {
                self.awaiting_elevation = true;
                CommandStep::NeedPoint
            }
            _ => CommandStep::NeedPoint,
        }
    }

    /// The segment from the last point to `end`, drawn by `SPRI_PIPE_SEGMENT`.
    fn segment_to(&self, end: [f64; 3]) -> CommandStep {
        let Some(last) = self.points.last().copied() else {
            return CommandStep::NeedPoint;
        };
        let apply = encode_apply_with_fittings(&self.params, &self.fittings, &[last, end]);
        let payload = apply.strip_prefix("SPRI_PIPE_APPLY ").unwrap_or(&apply);
        crate::command_line::dispatch(format!("SPRI_PIPE_SEGMENT {payload}"))
    }

    /// Attach the stored project record for the dialog's equivalent-length
    /// preview.
    pub fn with_project(mut self, project: Option<spri_model::Project>) -> Self {
        self.project = project;
        self
    }
}

impl InteractiveCommand for PipeCommand {
    fn prompt(&self) -> String {
        if self.points.is_empty() {
            t("pipes.specify_reference_point").to_string()
        } else if self.awaiting_elevation {
            tf(
                "pipes.elevation_change",
                &[("unit", &crate::units::current().unit(Quantity::Length))],
            )
        } else {
            t("pipes.specify_next_point_or_enter").to_string()
        }
    }

    /// Always a point step. A text step (which the typed `U`/`E` options of 0.1.4 needed)
    /// switches off the host's ortho, polar tracking and snap overrides and its elevation
    /// keeping, so the next click fell to elevation 0. Undo is Ctrl+Z ([`Self::on_undo_step`]);
    /// an elevation change is a relative point (`@0,0,3000`) or ortho along Z with a typed
    /// distance, both handled by the host.
    fn input_kind(&self) -> InteractiveInputKind {
        if self.awaiting_elevation {
            InteractiveInputKind::SingleToken
        } else {
            InteractiveInputKind::Point
        }
    }

    /// Ctrl+Z while drawing: remove the last drawn segment and go on from its start; before
    /// any segment, forget the start point.
    fn on_undo_step(&mut self) -> Option<CommandStep> {
        if self.dialog_pending || self.points.is_empty() {
            return None;
        }
        if self.continues_run {
            return Some(crate::command_line::dispatch("SPRI_PIPE_UNDO"));
        }
        self.points.clear();
        Some(CommandStep::NeedPoint)
    }

    fn on_text_input(&mut self, text: &str) -> CommandStep {
        let text = text.trim();
        let Some(last) = self.points.last().copied() else {
            return CommandStep::NeedPoint;
        };
        if self.awaiting_elevation {
            let Some(display) = crate::units::parse_number(text) else {
                // Not a number: back to the point prompt (Enter or a letter cancels E).
                self.awaiting_elevation = false;
                return self.on_option(text);
            };
            self.awaiting_elevation = false;
            let metres = crate::units::current().from_display(Quantity::Length, display);
            let rise = metres * self.units_per_metre;
            if !rise.is_finite() || rise.abs() < 1e-9 {
                return CommandStep::NeedPoint;
            }
            // A vertical pipe of that length; the run goes on from its end.
            return self.segment_to([last[0], last[1], last[2] + rise]);
        }
        if let Some(distance) = crate::units::parse_number(text) {
            // Direct distance entry along the cursor direction (the host leaves numbers to
            // a command that reads text).
            let Some(cursor) = self.cursor else {
                return CommandStep::NeedPoint;
            };
            let d = [
                cursor[0] - last[0],
                cursor[1] - last[1],
                cursor[2] - last[2],
            ];
            let length = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
            if length < 1e-12 || !distance.is_finite() || distance == 0.0 {
                return CommandStep::NeedPoint;
            }
            let scale = distance / length;
            return self.on_point([
                last[0] + d[0] * scale,
                last[1] + d[1] * scale,
                last[2] + d[2] * scale,
            ]);
        }
        self.on_option(text)
    }

    fn on_point(&mut self, pt: [f64; 3]) -> CommandStep {
        if let Some(step) = crate::draw::point_while_dialog(self.dialog_pending) {
            return step;
        }
        if self.points.is_empty() {
            self.points.push(pt);
            return CommandStep::NeedPoint;
        }
        // Each segment is drawn as soon as its end point is given, so Esc keeps what is
        // drawn and `U` (`SPRI_PIPE_UNDO`) can step back one point.
        // The end fitting goes on this segment's end; the next segment moves it on.
        self.awaiting_elevation = false;
        self.segment_to(pt)
    }

    fn on_enter(&mut self) -> CommandStep {
        if self.awaiting_elevation {
            // Enter at the elevation prompt goes back to the point prompt.
            self.awaiting_elevation = false;
            return CommandStep::NeedPoint;
        }
        // Everything drawn is already committed.
        CommandStep::Done
    }

    fn on_cursor_move(&mut self, pt: [f64; 3]) -> Vec<PreviewWire> {
        self.cursor = Some(pt);
        let Some(last) = self.points.last().copied() else {
            return Vec::new();
        };
        let mut points = self.points.clone();
        points.push(pt);
        vec![PreviewWire::new(points), PreviewWire::new(vec![last, pt])]
    }

    fn modal_dialog(&self) -> Option<DialogDef> {
        self.dialog_pending
            .then(|| pipe_dialog_with_fittings(&self.params, &self.fittings, self.project.as_ref()))
    }

    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        self.dialog_pending = false;
        match response {
            DialogResponse::Cancelled => CommandStep::Cancel,
            DialogResponse::Submitted(values) => {
                self.params = pipe_params_from_values(&values, &self.params);
                self.fittings = pipe_fittings_from_values(&values, &self.fittings, &self.params);
                if let Some(role) = self.forced_role {
                    self.params.role = role;
                }
                CommandStep::NeedPoint
            }
        }
    }
}

/// Encode the internal apply command for a pipe run with fittings.
///
/// `role|dn|series|f=<start>;<end>;<sonderlänge>;<table>|x,y,z|…`
pub fn encode_apply_with_fittings(
    params: &PipeParams,
    fittings: &PipeFittings,
    points: &[[f64; 3]],
) -> String {
    let mut text = format!(
        "SPRI_PIPE_APPLY {}|{}|{}|f={};{};{:.6};{};{};{};{};{:.6};{};{};{}",
        params.role.legacy_letter(),
        params.dn_mm,
        sanitize(&params.series),
        encode_fitting_choice(fittings.start),
        encode_fitting_choice(fittings.end),
        fittings.extra_equivalent_m,
        fittings
            .table_id
            .map(|id| id.to_string())
            .unwrap_or_default(),
        if fittings.automatic { "1" } else { "0" },
        {
            // `ε` and the material C share one field: `0.500000~c=120`.
            let mut slot = params
                .roughness_mm
                .filter(|value| value.is_finite() && *value > 0.0)
                .map(|value| format!("{value:.6}"))
                .unwrap_or_default();
            if let Some(c) = params
                .c_factor
                .filter(|value| value.is_finite() && *value > 0.0)
            {
                slot.push_str(&format!("~c={c}"));
            }
            slot
        },
        encode_custom_si(&fittings.custom),
        fittings.reducer_equivalent_m,
        encode_identity_field(&params.number),
        encode_identity_field(&params.sub_number),
        encode_identity_field(&params.remark)
    );
    for point in points {
        text.push('|');
        text.push_str(&encode_point(*point));
    }
    text
}

/// Decode the internal apply command including fittings.
pub fn decode_apply_full(
    payload: &str,
) -> Result<(PipeParams, PipeFittings, Vec<[f64; 3]>), DrawError> {
    let mut fields = payload.split('|').peekable();
    let role = fields
        .next()
        .and_then(PipeParams::parse_role)
        .ok_or_else(|| {
            DrawError::MalformedCommand(tf(
                "pipes.role_in",
                &[("payload", &format!("{:?}", payload))],
            ))
        })?;
    let dn = fields
        .next()
        .ok_or_else(|| DrawError::MalformedCommand("dn".to_string()))?
        .parse::<i32>()
        .map_err(|_| DrawError::MalformedCommand("dn".to_string()))?;
    let series = fields.next().unwrap_or("DIN").to_string();
    let mut fittings = PipeFittings::default();
    let mut roughness_mm = None;
    let mut c_factor = None;
    let mut number = String::new();
    let mut sub_number = String::new();
    let mut remark = String::new();
    if fields.peek().is_some_and(|field| field.starts_with("f=")) {
        if let Some(field) = fields.next() {
            (fittings, roughness_mm, c_factor, number, sub_number, remark) =
                parse_fittings_field(field)?;
        }
    }
    let mut points = Vec::new();
    for field in fields {
        points.push(parse_point(field)?);
    }
    if points.len() < 2 {
        return Err(DrawError::NotEnoughPoints);
    }
    Ok((
        PipeParams {
            role,
            dn_mm: dn,
            series,
            roughness_mm,
            c_factor,
            number,
            sub_number,
            remark,
        },
        fittings,
        points,
    ))
}

fn encode_fitting_choice(choice: FittingChoice) -> String {
    match choice.kind {
        Some(kind) if choice.count > 0 => {
            format!("{}{}", kind.legacy_letter(), choice.count)
        }
        _ => "-".to_string(),
    }
}

/// Escape a free-text identity field for the `;`/`|` separated apply payload.
fn encode_identity_field(text: &str) -> String {
    text.replace(['|', ';', '\n', '\r', '\t'], "_")
}

/// Decoded `f=` field: fittings, roughness ε, material C, number, sub-number, remark.
type FittingsField = (
    PipeFittings,
    Option<f64>,
    Option<f64>,
    String,
    String,
    String,
);

fn parse_fittings_field(field: &str) -> Result<FittingsField, DrawError> {
    let mut parts = field.trim_start_matches("f=").split(';');
    let start = parse_fitting_choice(parts.next().unwrap_or("-"))?;
    let end = parse_fitting_choice(parts.next().unwrap_or("-"))?;
    let extra_equivalent_m = parts
        .next()
        .filter(|value| !value.is_empty())
        .map(|value| {
            value.parse::<f64>().map_err(|_| {
                DrawError::MalformedCommand(tf(
                    "pipes.sonderl_nge_in",
                    &[("field", &format!("{:?}", field))],
                ))
            })
        })
        .transpose()?
        .unwrap_or(0.0);
    if !extra_equivalent_m.is_finite() || extra_equivalent_m < 0.0 {
        return Err(DrawError::MalformedCommand(tf(
            "pipes.sonderl_nge_in",
            &[("field", &format!("{:?}", field))],
        )));
    }
    let table_id = parts
        .next()
        .filter(|value| !value.is_empty())
        .map(|value| {
            value.parse::<i32>().map_err(|_| {
                DrawError::MalformedCommand(tf(
                    "pipes.table_in",
                    &[("field", &format!("{:?}", field))],
                ))
            })
        })
        .transpose()?;
    let automatic = parts
        .next()
        .map(|value| value != "0" && !value.eq_ignore_ascii_case("false"))
        .unwrap_or(true);
    let rough_slot = parts.next().unwrap_or_default();
    let (rough_text, c_text) = rough_slot.split_once("~c=").unwrap_or((rough_slot, ""));
    let c_factor = c_text
        .parse::<f64>()
        .ok()
        .filter(|value| value.is_finite() && *value > 0.0);
    let roughness_mm = Some(rough_text)
        .filter(|value| !value.is_empty())
        .map(|value| {
            value.parse::<f64>().map_err(|_| {
                DrawError::MalformedCommand(tf(
                    "pipes.roughness_in",
                    &[("field", &format!("{:?}", field))],
                ))
            })
        })
        .transpose()?
        .filter(|value| value.is_finite() && *value > 0.0);
    let custom = parts.next().map(parse_custom_si).unwrap_or_default();
    let reducer_equivalent_m = parts
        .next()
        .filter(|value| !value.is_empty())
        .and_then(|value| value.parse::<f64>().ok())
        .filter(|value| value.is_finite() && *value >= 0.0)
        .unwrap_or(0.0);
    let number = parts.next().unwrap_or_default().to_string();
    let sub_number = parts.next().unwrap_or_default().to_string();
    let remark = parts.next().unwrap_or_default().to_string();
    Ok((
        PipeFittings {
            start,
            end,
            extra_equivalent_m,
            table_id,
            automatic,
            custom,
            reducer_equivalent_m,
        },
        roughness_mm,
        c_factor,
        number,
        sub_number,
        remark,
    ))
}

fn parse_fitting_choice(text: &str) -> Result<FittingChoice, DrawError> {
    let text = text.trim();
    if text.is_empty() || text == "-" {
        return Ok(FittingChoice::default());
    }
    let mut chars = text.chars();
    let letter = chars.next().ok_or_else(|| {
        DrawError::MalformedCommand(tf("pipes.fitting", &[("text", &format!("{:?}", text))]))
    })?;
    let kind = FittingKind::from_legacy_letter(letter);
    let rest: String = chars.collect();
    let count = if rest.is_empty() {
        1
    } else {
        rest.parse::<u32>().map_err(|_| {
            DrawError::MalformedCommand(tf(
                "pipes.fitting_count",
                &[("text", &format!("{:?}", text))],
            ))
        })?
    };
    Ok(FittingChoice::new(kind, count))
}

/// Apply a pipe run: one stamped `LINE` per point pair, one undo group.
#[cfg(test)]
pub fn apply_pipe_run(
    host: &mut dyn HostApi,
    params: &PipeParams,
    points: &[[f64; 3]],
) -> Result<usize, DrawError> {
    apply_pipe_run_with_fittings(host, params, &PipeFittings::default(), points)
}

/// Apply a pipe run with fittings.
///
/// The start fitting goes on the first segment, the end fitting on the last;
/// the Sonderlänge is written once, to the first segment. Intermediate
/// segments (and the second end of the first segment) stay free, so a run is
/// not counted twice at a shared node.
pub fn apply_pipe_run_with_fittings(
    host: &mut dyn HostApi,
    params: &PipeParams,
    fittings: &PipeFittings,
    points: &[[f64; 3]],
) -> Result<usize, DrawError> {
    if points.len() < 2 {
        return Err(DrawError::NotEnoughPoints);
    }
    let run = PipeId::new();
    let layer = params.layer();
    let last = points.len() - 2;
    let mut result = Ok(points.len() - 1);
    crate::undo::begin(host, t("pipes.pipes"));
    for (index, pair) in points.windows(2).enumerate() {
        let mut segment = fittings.clone();
        if index != 0 {
            segment.start = FittingChoice::default();
            segment.extra_equivalent_m = 0.0;
        }
        if index != last {
            segment.end = FittingChoice::default();
        }
        let mut extra = BTreeMap::new();
        write_fittings_to_extra(&mut extra, &segment);
        write_roughness_to_extra(&mut extra, params.roughness_mm);
        write_c_to_extra(&mut extra, params.c_factor);
        write_run_identity(&mut extra, params, index);
        let stamp = PipeStamp {
            id: PipeId::new(),
            role: Some(params.role),
            nominal_dn_mm: Some(params.dn_mm),
            series: Some(params.series.clone()),
            geometry: Some(GeometrySource::Stored),
            run: Some(run),
            extra,
        };
        if let Err(error) = add_line(host, pair[0], pair[1], layer, stamp) {
            result = Err(error);
            break;
        }
    }
    crate::undo::end(host);
    let segments = result?;
    super::placement_info(
        host,
        &tf(
            "pipes.segment_s_on_dn",
            &[
                ("segments", &segments),
                ("layer", &layer),
                ("legacy_letter", &params.role.legacy_letter()),
                ("dn_mm", &params.dn_mm),
            ],
        ),
    );
    Ok(segments)
}

/// Add one pipe `LINE` with its XDATA stamp.
fn add_line(
    host: &mut dyn HostApi,
    start: [f64; 3],
    end: [f64; 3],
    layer: &str,
    stamp: PipeStamp,
) -> Result<Handle, DrawError> {
    let mut line = Line::from_points(vector(start), vector(end));
    line.common.layer = layer.to_string();
    let handle = host.add_entity(ocs_plugin_api::host::EntityType::Line(line));
    if handle.is_null() {
        return Err(DrawError::HostRefused {
            operation: "add_entity",
        });
    }
    write_stamp(host, handle, &EntityStamp::Pipe(stamp))?;
    Ok(handle)
}

/// Add a stamped pipe line; used by the symbol commands too.
pub(crate) fn add_stamped_pipe_line(
    host: &mut dyn HostApi,
    start: [f64; 3],
    end: [f64; 3],
    stamp: PipeStamp,
) -> Result<Handle, DrawError> {
    let layer = role_layer(stamp.role.unwrap_or(PipeRole::Strangrohr));
    add_line(host, start, end, layer, stamp)
}

/// `SPRI_CONVERT`: stamp selected lines, explode selected polylines.
pub fn apply_convert(
    host: &mut dyn HostApi,
    params: &PipeParams,
    handles: &[Handle],
) -> Result<usize, DrawError> {
    let layer = params.layer();
    let mut converted = 0usize;
    crate::undo::begin(host, t("pipes.convert"));
    let mut result = Ok(());
    for &handle in handles {
        let Some(entity) = host.document().get_entity(handle).cloned() else {
            result = Err(DrawError::MissingEntity {
                handle: handle.to_string(),
            });
            break;
        };
        match entity {
            ocs_plugin_api::host::EntityType::Line(mut line) => {
                line.common.layer = layer.to_string();
                if !host.update_entity(ocs_plugin_api::host::EntityType::Line(line)) {
                    result = Err(DrawError::HostRefused {
                        operation: "update_entity",
                    });
                    break;
                }
                let stamp = pipe_stamp(params, None);
                if let Err(error) = write_stamp(host, handle, &EntityStamp::Pipe(stamp)) {
                    result = Err(error.into());
                    break;
                }
                converted += 1;
            }
            ocs_plugin_api::host::EntityType::LwPolyline(polyline) => {
                let points: Vec<[f64; 3]> = polyline
                    .vertices
                    .iter()
                    .map(|vertex| [vertex.location.x, vertex.location.y, polyline.elevation])
                    .collect();
                if points.len() < 2 {
                    continue;
                }
                let closed = polyline.is_closed;
                let segment_count = if closed {
                    points.len()
                } else {
                    points.len() - 1
                };
                for index in 0..segment_count {
                    let next = (index + 1) % points.len();
                    let stamp = pipe_stamp(params, None);
                    if let Err(error) =
                        add_stamped_pipe_line(host, points[index], points[next], stamp)
                    {
                        result = Err(error);
                        break;
                    }
                    converted += 1;
                }
                if result.is_err() {
                    break;
                }
                host.remove_entity(handle);
            }
            other => host.push_info(&tf(
                "pipes.ignored_an_unsupported_entity_on",
                &[("handle", &other.common().handle)],
            )),
        }
    }
    crate::undo::end(host);
    result?;
    host.push_info(&tf(
        "pipes.pipe_segment_s_stamped_on",
        &[("converted", &converted), ("layer", &layer)],
    ));
    Ok(converted)
}

/// Interactive `SPRI_CONVERT` selection command.
///
/// The user picks or window-selects `LINE`/`LWPOLYLINE` entities; the command
/// finishes with `SPRI_CONVERT_APPLY role|dn|series|handle,handle,…`.
pub struct ConvertCommand {
    params: PipeParams,
    /// The settings dialog is still pending.
    dialog_pending: bool,
    /// Current selection (the host reports the full set after every pick).
    selected: Vec<Handle>,
}

impl ConvertCommand {
    /// New command for `params`, selecting immediately (no dialog).
    pub fn new(params: PipeParams) -> Self {
        Self {
            params,
            dialog_pending: false,
            selected: Vec::new(),
        }
    }

    /// New command that shows its settings dialog before selecting.
    pub fn new_with_dialog(params: PipeParams) -> Self {
        Self {
            params,
            dialog_pending: true,
            selected: Vec::new(),
        }
    }

    /// Lines selected before the command started: converted right after the dialog.
    pub fn with_preselection(mut self, handles: Vec<Handle>) -> Self {
        self.selected = handles;
        self
    }
}

/// The lines and polylines among `handles` that `SPRI_CONVERT` can turn into pipes
/// (plugin elements excluded).
pub fn convertible_lines(host: &dyn HostApi, handles: &[Handle]) -> Vec<Handle> {
    handles
        .iter()
        .copied()
        .filter(|handle| {
            matches!(
                host.document().get_entity(*handle),
                Some(
                    ocs_plugin_api::host::EntityType::Line(_)
                        | ocs_plugin_api::host::EntityType::LwPolyline(_)
                        | ocs_plugin_api::host::EntityType::Polyline(_)
                        | ocs_plugin_api::host::EntityType::Polyline2D(_)
                        | ocs_plugin_api::host::EntityType::Polyline3D(_)
                )
            ) && !matches!(crate::persist::read_stamp(host, *handle), Ok(Some(_)))
        })
        .collect()
}

impl InteractiveCommand for ConvertCommand {
    fn prompt(&self) -> String {
        t("pipes.select_lines_or_polylines_to").to_string()
    }

    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }

    fn is_selection_gathering(&self) -> bool {
        true
    }

    fn accepts_drag_selection(&self) -> bool {
        true
    }

    fn selection_rejects_locked_layers(&self) -> bool {
        true
    }

    fn on_selection_complete(&mut self, handles: Vec<Handle>) -> CommandStep {
        // The host reports the full selection after every pick or window;
        // keep gathering until Enter.
        self.selected = handles;
        CommandStep::NeedPoint
    }

    fn on_enter(&mut self) -> CommandStep {
        if self.selected.is_empty() {
            return CommandStep::Done;
        }
        crate::command_line::dispatch(encode_convert_apply(&self.params, &self.selected))
    }

    fn modal_dialog(&self) -> Option<DialogDef> {
        self.dialog_pending.then(|| pipe_dialog(&self.params))
    }

    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        self.dialog_pending = false;
        match response {
            DialogResponse::Cancelled => CommandStep::Cancel,
            DialogResponse::Submitted(values) => {
                self.params = pipe_params_from_values(&values, &self.params);
                if self.selected.is_empty() {
                    CommandStep::NeedPoint
                } else {
                    crate::command_line::dispatch(encode_convert_apply(
                        &self.params,
                        &self.selected,
                    ))
                }
            }
        }
    }
}

/// Encode the internal convert apply command.
pub fn encode_convert_apply(params: &PipeParams, handles: &[Handle]) -> String {
    format!(
        "SPRI_CONVERT_APPLY {}|{}|{}|{}",
        params.role.legacy_letter(),
        params.dn_mm,
        sanitize(&params.series),
        encode_handles(handles)
    )
}

/// Decode the internal convert apply command.
pub fn decode_convert_apply(payload: &str) -> Result<(PipeParams, Vec<Handle>), DrawError> {
    let mut fields = payload.split('|');
    let role = fields
        .next()
        .and_then(PipeParams::parse_role)
        .ok_or_else(|| DrawError::MalformedCommand(format!("role in {payload:?}")))?;
    let dn = fields
        .next()
        .ok_or_else(|| DrawError::MalformedCommand("dn".to_string()))?
        .parse::<i32>()
        .map_err(|_| DrawError::MalformedCommand("dn".to_string()))?;
    let series = fields.next().unwrap_or("DIN").to_string();
    let handles = parse_handles(fields.next().unwrap_or(""))?;
    if handles.is_empty() {
        return Err(DrawError::MalformedCommand(
            t("pipes.no_handles").to_string(),
        ));
    }
    Ok((
        PipeParams {
            role,
            dn_mm: dn,
            series,
            roughness_mm: None,
            ..PipeParams::default()
        },
        handles,
    ))
}

/// Encode drawing handles as decimal `u64`s.
pub(crate) fn encode_handles(handles: &[Handle]) -> String {
    handles
        .iter()
        .map(|handle| handle.value().to_string())
        .collect::<Vec<_>>()
        .join(",")
}

/// Parse decimal `u64` handles.
pub(crate) fn parse_handles(text: &str) -> Result<Vec<Handle>, DrawError> {
    if text.is_empty() {
        return Ok(Vec::new());
    }
    text.split(',')
        .map(|value| {
            value
                .parse::<u64>()
                .map(Handle::new)
                .map_err(|_| DrawError::MalformedCommand(format!("handle {value:?}")))
        })
        .collect()
}

/// A new pipe stamp with a fresh id.
pub(crate) fn pipe_stamp(params: &PipeParams, run: Option<PipeId>) -> PipeStamp {
    let mut extra = BTreeMap::new();
    write_roughness_to_extra(&mut extra, params.roughness_mm);
    write_c_to_extra(&mut extra, params.c_factor);
    write_identity_if_any(&mut extra, params);
    PipeStamp {
        id: PipeId::new(),
        role: Some(params.role),
        nominal_dn_mm: Some(params.dn_mm),
        series: Some(params.series.clone()),
        geometry: Some(GeometrySource::Stored),
        run,
        extra,
    }
}

/// Stamp `extra` key for the per-pipe absolute roughness ε in millimetres
/// (read by `calc::gather` into `Pipe::roughness`).
const EXTRA_ROUGHNESS: &str = "eps";

/// Stamp `extra` keys for the editable pipe identity.
pub(crate) const EXTRA_NUMBER: &str = "pnum";
pub(crate) const EXTRA_SUB_NUMBER: &str = "psub";
pub(crate) const EXTRA_REMARK: &str = "premark";
/// Marker written only by the pipe dialog / SPRI_EDIT / Properties, so a
/// recalculation never mistakes an automatically numbered pipe for a manual
/// one.
pub(crate) const EXTRA_IDENTITY_SET: &str = "pid";

/// Write the pipe number, sub-number and remark into a stamp's `extra` map
/// (all three, so clearing a field removes the old value).
pub(crate) fn write_identity_to_extra(extra: &mut BTreeMap<String, String>, params: &PipeParams) {
    extra.insert(EXTRA_NUMBER.to_string(), params.number.clone());
    extra.insert(EXTRA_SUB_NUMBER.to_string(), params.sub_number.clone());
    extra.insert(EXTRA_REMARK.to_string(), params.remark.clone());
    extra.insert(EXTRA_IDENTITY_SET.to_string(), "1".to_string());
}

/// Write the identity only when the user entered at least one value; a fresh
/// pipe with no number keeps the automatic numbering. Only the entered
/// fields are written so a remark alone does not clear the number.
fn write_identity_if_any(extra: &mut BTreeMap<String, String>, params: &PipeParams) {
    let mut wrote = false;
    for (key, value) in [
        (EXTRA_NUMBER, &params.number),
        (EXTRA_SUB_NUMBER, &params.sub_number),
        (EXTRA_REMARK, &params.remark),
    ] {
        if !value.trim().is_empty() {
            extra.insert(key.to_string(), value.clone());
            wrote = true;
        }
    }
    if wrote {
        extra.insert(EXTRA_IDENTITY_SET.to_string(), "1".to_string());
    }
}

/// Write the identity of one segment of a run: the run number is shared by
/// every segment and `Unternummer` is the 1-based segment index (`R12-1`,
/// `R12-2`, …). The remark describes the run and is written
/// once, on the first segment.
fn write_run_identity(
    extra: &mut BTreeMap<String, String>,
    params: &PipeParams,
    segment_index: usize,
) {
    let has_number = !params.number.trim().is_empty();
    let has_sub_number = !params.sub_number.trim().is_empty();
    let has_remark = segment_index == 0 && !params.remark.trim().is_empty();
    if !(has_number || has_sub_number || has_remark) {
        return;
    }
    if has_number {
        extra.insert(EXTRA_NUMBER.to_string(), params.number.clone());
    }
    let explicit_sub = params.sub_number.trim();
    let numeric_start = explicit_sub.parse::<u32>().ok().filter(|index| *index > 0);
    match (numeric_start, has_number) {
        (Some(start), _) => {
            let sub_number = start.saturating_add(segment_index as u32);
            extra.insert(EXTRA_SUB_NUMBER.to_string(), sub_number.to_string());
        }
        // A typed non-numeric sub-number is kept verbatim (the check reports
        // it); only the first segment carries it, later segments stay unset.
        (None, _) if has_sub_number && segment_index == 0 => {
            extra.insert(EXTRA_SUB_NUMBER.to_string(), params.sub_number.clone());
        }
        // No typed sub-number: a numbered run numbers its segments 1…n.
        (None, true) => {
            extra.insert(
                EXTRA_SUB_NUMBER.to_string(),
                (segment_index as u32 + 1).to_string(),
            );
        }
        (None, false) => {}
    }
    if has_remark {
        extra.insert(EXTRA_REMARK.to_string(), params.remark.clone());
    }
    // A single-segment run still needs the marker so the gather hook applies
    // the typed identity (and the check sees the label).
    extra.insert(EXTRA_IDENTITY_SET.to_string(), "1".to_string());
}

/// Gather hook: copy the editable pipe identity from the stamps after the
/// automatic numbering ran, so a user-entered number wins.
pub(crate) fn apply_stored_identity(network: &mut spri_model::Network, found: &[StampedEntity]) {
    for item in found {
        let EntityStamp::Pipe(stamp) = &item.stamp else {
            continue;
        };
        if !stamp
            .extra
            .get(EXTRA_IDENTITY_SET)
            .is_some_and(|value| value == "1")
        {
            continue;
        }
        if let Some(pipe) = network.pipes.get_mut(&stamp.id) {
            if let Some(number) = stamp.extra.get(EXTRA_NUMBER) {
                pipe.number = number.clone();
            }
            if let Some(sub_number) = stamp.extra.get(EXTRA_SUB_NUMBER) {
                pipe.sub_number = spri_model::network::normalise_sub_number(sub_number);
            }
            if let Some(remark) = stamp.extra.get(EXTRA_REMARK) {
                pipe.remark = remark.clone();
            }
        }
    }
    // A split copies the identity stamp to both halves; restore the segment
    // chain `1,2,3…` along the run after the typed identity has been applied.
    crate::features::numbering::renumber_split_segments(network);
}

/// Write or clear the per-pipe roughness override (`eps`, mm).
/// Write the material C (`c`); the project default leaves the key out.
pub(crate) fn write_c_to_extra(extra: &mut BTreeMap<String, String>, c_factor: Option<f64>) {
    if let Some(c) = c_factor.filter(|value| value.is_finite() && *value > 0.0) {
        extra.insert("c".to_string(), format!("{c:.6}"));
    }
}

pub(crate) fn write_roughness_to_extra(
    extra: &mut BTreeMap<String, String>,
    roughness_mm: Option<f64>,
) {
    match roughness_mm.filter(|value| value.is_finite() && *value > 0.0) {
        Some(value) => {
            extra.insert(EXTRA_ROUGHNESS.to_string(), format!("{value:.6}"));
        }
        None => {
            extra.remove(EXTRA_ROUGHNESS);
        }
    }
}

/// Stamp `extra` keys used by [`PipeFittings`].
const EXTRA_START_KIND: &str = "fstart";
const EXTRA_START_COUNT: &str = "fstart_n";
pub(crate) const EXTRA_END_KIND: &str = "fend";
pub(crate) const EXTRA_END_COUNT: &str = "fend_n";
const EXTRA_SPECIAL_LENGTH: &str = "zlaenge";
const EXTRA_TABLE: &str = "aequi";
/// `"0"` switches automatic fittings off; absent/anything else = on.
const EXTRA_AUTOMATIC: &str = "fauto";
/// Custom fittings `name:count:length_m` (comma-separated).
const EXTRA_CUSTOM: &str = "cfittings";
/// Per-pipe reducer equivalent length (m); absent = project default.
const EXTRA_REDUCER: &str = "reducer_eq";

/// Write fittings and Sonderlänge into a pipe stamp's `extra` map,
/// replacing any previous fitting keys.
pub(crate) fn write_fittings_to_extra(
    extra: &mut BTreeMap<String, String>,
    fittings: &PipeFittings,
) {
    for key in [
        EXTRA_START_KIND,
        EXTRA_START_COUNT,
        EXTRA_END_KIND,
        EXTRA_END_COUNT,
        EXTRA_SPECIAL_LENGTH,
        EXTRA_TABLE,
        EXTRA_AUTOMATIC,
        EXTRA_CUSTOM,
        EXTRA_REDUCER,
        // The Properties panel writes one generic `fittings` key; when the
        // pipe dialog writes the per-end keys it must remove the older key,
        // otherwise the stale generic value wins in `record_from_stamp`.
        "fittings",
    ] {
        extra.remove(key);
    }
    write_fitting_choice(extra, EXTRA_START_KIND, EXTRA_START_COUNT, fittings.start);
    write_fitting_choice(extra, EXTRA_END_KIND, EXTRA_END_COUNT, fittings.end);
    if fittings.extra_equivalent_m > 0.0 {
        extra.insert(
            EXTRA_SPECIAL_LENGTH.to_string(),
            format!("{:.6}", fittings.extra_equivalent_m),
        );
    }
    if let Some(table_id) = fittings.table_id {
        extra.insert(EXTRA_TABLE.to_string(), table_id.to_string());
    }
    if !fittings.automatic {
        extra.insert(EXTRA_AUTOMATIC.to_string(), "0".to_string());
    }
    if !fittings.custom.is_empty() {
        extra.insert(EXTRA_CUSTOM.to_string(), encode_custom_si(&fittings.custom));
    }
    if fittings.reducer_equivalent_m > 0.0 {
        extra.insert(
            EXTRA_REDUCER.to_string(),
            format!("{:.6}", fittings.reducer_equivalent_m),
        );
    }
}

/// Bring the dialog's per-end fitting keys in line with an aggregate
/// Properties entry (`fittings`), when they no longer add up to it: the first
/// two kinds go to the start/end. Unchanged
/// counts keep the dialog's own start/end split.
pub(crate) fn sync_end_keys_with_aggregate(
    extra: &mut BTreeMap<String, String>,
    aggregate: &[spri_model::FittingCount],
) {
    let start = read_fitting_choice(
        extra.get(EXTRA_START_KIND).map(String::as_str),
        extra.get(EXTRA_START_COUNT).map(String::as_str),
    );
    let end = read_fitting_choice(
        extra.get(EXTRA_END_KIND).map(String::as_str),
        extra.get(EXTRA_END_COUNT).map(String::as_str),
    );
    let mut current: BTreeMap<FittingKind, u32> = BTreeMap::new();
    for choice in [start, end] {
        if let Some(kind) = choice.kind {
            *current.entry(kind).or_default() += choice.count;
        }
    }
    let wanted: BTreeMap<FittingKind, u32> = aggregate
        .iter()
        .filter(|count| count.count > 0)
        .map(|count| (count.kind, count.count))
        .collect();
    if current == wanted {
        return;
    }
    let mut kinds = wanted.iter().map(|(kind, count)| FittingChoice {
        kind: Some(*kind),
        count: *count,
    });
    for key in [
        EXTRA_START_KIND,
        EXTRA_START_COUNT,
        EXTRA_END_KIND,
        EXTRA_END_COUNT,
    ] {
        extra.remove(key);
    }
    if let Some(choice) = kinds.next() {
        write_fitting_choice(extra, EXTRA_START_KIND, EXTRA_START_COUNT, choice);
    }
    if let Some(choice) = kinds.next() {
        write_fitting_choice(extra, EXTRA_END_KIND, EXTRA_END_COUNT, choice);
    }
}

fn write_fitting_choice(
    extra: &mut BTreeMap<String, String>,
    kind_key: &str,
    count_key: &str,
    choice: FittingChoice,
) {
    let Some(kind) = choice.kind else {
        return;
    };
    if choice.count == 0 {
        return;
    }
    extra.insert(kind_key.to_string(), kind.legacy_letter().to_string());
    extra.insert(count_key.to_string(), choice.count.to_string());
}

/// Read fittings and Sonderlänge from a pipe stamp (defaults when absent).
pub(crate) fn pipe_fittings_from_stamp(stamp: &PipeStamp) -> PipeFittings {
    let mut start = read_fitting_choice(
        stamp.extra.get(EXTRA_START_KIND).map(String::as_str),
        stamp.extra.get(EXTRA_START_COUNT).map(String::as_str),
    );
    let mut end = read_fitting_choice(
        stamp.extra.get(EXTRA_END_KIND).map(String::as_str),
        stamp.extra.get(EXTRA_END_COUNT).map(String::as_str),
    );
    // A Properties edit writes the aggregate `fittings` key, which the
    // calculation uses; the dialog must show the same counts, or its OK wrote
    // the old per-end ones back over the edit.
    // The dialog has one kind per end: the first two kinds map losslessly; a
    // third and further kinds are only kept while the dialog leaves the
    // fittings unchanged (it writes them only when they were edited).
    if let Some(aggregate) = stamp.extra.get("fittings") {
        if let Ok(counts) = crate::persist::parse_fittings(aggregate) {
            let mut kinds = counts.iter().filter(|count| count.count > 0);
            start = kinds
                .next()
                .map_or_else(FittingChoice::default, |count| FittingChoice {
                    kind: Some(count.kind),
                    count: count.count,
                });
            end = kinds
                .next()
                .map_or_else(FittingChoice::default, |count| FittingChoice {
                    kind: Some(count.kind),
                    count: count.count,
                });
        }
    }
    let extra_equivalent_m = stamp
        .extra
        .get(EXTRA_SPECIAL_LENGTH)
        .and_then(|value| value.parse::<f64>().ok())
        .filter(|value| value.is_finite() && *value >= 0.0)
        .unwrap_or(0.0);
    let table_id = stamp
        .extra
        .get(EXTRA_TABLE)
        .and_then(|value| value.parse::<i32>().ok());
    let automatic = stamp.extra.get(EXTRA_AUTOMATIC).map_or(true, |value| {
        value != "0" && !value.eq_ignore_ascii_case("false")
    });
    let custom = stamp
        .extra
        .get(EXTRA_CUSTOM)
        .map(|value| parse_custom_si(value))
        .unwrap_or_default();
    let reducer_equivalent_m = stamp
        .extra
        .get(EXTRA_REDUCER)
        .and_then(|value| value.parse::<f64>().ok())
        .filter(|value| value.is_finite() && *value >= 0.0)
        .unwrap_or(0.0);
    PipeFittings {
        start,
        end,
        extra_equivalent_m,
        table_id,
        automatic,
        custom,
        reducer_equivalent_m,
    }
}

fn read_fitting_choice(kind: Option<&str>, count: Option<&str>) -> FittingChoice {
    let Some(kind) = kind.and_then(|value| value.chars().next()) else {
        return FittingChoice::default();
    };
    let count = count
        .and_then(|value| value.parse::<u32>().ok())
        .unwrap_or(1);
    FittingChoice {
        kind: Some(FittingKind::from_legacy_letter(kind)),
        count,
    }
}

/// Gather hook: copy stamp fittings and Sonderlänge into the model pipes.
///
/// Called from `calc/mod.rs` after the topology is built, before the solver
/// sees the network.
pub(crate) fn apply_stored_fittings(
    project: &spri_model::Project,
    network: &mut spri_model::Network,
    found: &[StampedEntity],
) {
    // The settings/run standard, not the live header copy.
    let standard = crate::setup::command::settings_of(project).standard.label();
    // An imported drawing carries no pipe-size series; its project table prices
    // the fittings. The old stamp label is display data and must not re-select
    // a catalog variant.
    let imported_drawing = crate::features::spricad_import::is_spricad_import(project);
    for item in found {
        let EntityStamp::Pipe(stamp) = &item.stamp else {
            continue;
        };
        let fittings = pipe_fittings_from_stamp(stamp);
        let Some(pipe) = network.pipes.get_mut(&stamp.id) else {
            continue;
        };
        // One source for the pipe series: migrate a legacy
        // stamp label to the catalog id so the solver and the stamp resolver
        // read the same variant table. Unknown values stay untouched (the
        // draw command reports them).
        if !imported_drawing {
            if let Some(series) = stamp.series.as_deref() {
                if let Some(id) = spri_catalog::canonical_series_id(standard, series) {
                    pipe.material = Some(id.to_string());
                }
            }
        }
        pipe.automatic_fittings = fittings.automatic;
        if fittings.is_empty() {
            continue;
        }
        pipe.fittings = fittings.counts();
        pipe.extra_equivalent_length = Length::from_m(fittings.extra_equivalent_m);
        pipe.custom_fittings = fittings.custom;
        pipe.reducer_equivalent_length = Length::from_m(fittings.reducer_equivalent_m);
    }
    // A LINE split at a symbol yields pieces with new ids that the loop above does not reach;
    // they carry the stamp's raw series (`DIN`), which prices from the project table while the
    // first piece uses the canonical variant. Migrate every piece the same way, so one drawn
    // line has one bore (the copy-onto-a-pipe case: DN32 35.9 vs 36.0 mm).
    if !imported_drawing {
        for pipe in network.pipes.values_mut() {
            if let Some(id) = pipe
                .material
                .as_deref()
                .and_then(|series| spri_catalog::canonical_series_id(standard, series))
            {
                pipe.material = Some(id.to_string());
            }
        }
    }
}

/// Encode one point as `x,y,z`.
pub(crate) fn encode_point(point: [f64; 3]) -> String {
    format!("{:.6},{:.6},{:.6}", point[0], point[1], point[2])
}

/// Parse `x,y` or `x,y,z` (missing Z = 0).
pub(crate) fn parse_point(text: &str) -> Result<[f64; 3], DrawError> {
    let mut values = text.split(',');
    let mut parse = |name: &'static str| -> Result<f64, DrawError> {
        values
            .next()
            .ok_or(DrawError::MalformedCommand(format!("point {text:?}")))?
            .parse::<f64>()
            .map_err(|_| DrawError::MalformedCommand(format!("{name} in {text:?}")))
    };
    let x = parse("x")?;
    let y = parse("y")?;
    let z = values.next().map_or(Ok(0.0), |value| {
        value
            .parse::<f64>()
            .map_err(|_| DrawError::MalformedCommand(format!("z in {text:?}")))
    })?;
    Ok([x, y, z])
}

/// Replace separators that would break the internal command string.
pub(crate) fn sanitize(text: &str) -> String {
    text.replace(['|', ' ', '\t', '\n'], "_")
}

/// CAD vector from a point.
pub(crate) fn vector(point: [f64; 3]) -> Vector3 {
    Vector3::new(point[0], point[1], point[2])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fittings() -> PipeFittings {
        PipeFittings {
            start: FittingChoice::new(FittingKind::Bogen, 2),
            end: FittingChoice::new(FittingKind::Winkel, 1),
            extra_equivalent_m: 0.5,
            table_id: Some(2),
            automatic: true,
            custom: Vec::new(),
            reducer_equivalent_m: 0.0,
        }
    }

    #[test]
    fn apply_payload_round_trips_fittings() {
        let payload = encode_apply_with_fittings(
            &PipeParams::default(),
            &fittings(),
            &[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0]],
        );
        let (_, rest) = payload.split_once(' ').expect("command name");
        let (_, decoded, points) = decode_apply_full(rest).expect("decode");
        assert_eq!(decoded, fittings());
        assert_eq!(points.len(), 2);
    }

    #[test]
    fn custom_fittings_and_reducer_length_round_trip_through_dialog_and_stamp() {
        let mut value = fittings();
        value.custom = vec![
            spri_model::CustomFitting::new("SIHI valve", 2, Length::from_m(1.25)),
            spri_model::CustomFitting::new("Strainer", 1, Length::from_m(0.4)),
        ];
        value.reducer_equivalent_m = 0.15;

        // Dialog text in display units.
        let text = encode_custom_display(&value.custom, Units::Metric);
        assert_eq!(parse_custom_display(&text, Units::Metric), value.custom);
        let us = encode_custom_display(&value.custom, Units::Us);
        let back = parse_custom_display(&us, Units::Us);
        assert!((back[0].equivalent_length.m() - 1.25).abs() < 1e-3);

        // Stamp and internal apply payload in SI metres.
        let mut stamp = pipe_stamp(&PipeParams::default(), None);
        write_fittings_to_extra(&mut stamp.extra, &value);
        assert_eq!(pipe_fittings_from_stamp(&stamp), value);
        let payload = encode_apply_with_fittings(
            &PipeParams::default(),
            &value,
            &[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0]],
        );
        let (_, rest) = payload.split_once(' ').expect("command name");
        let (_, decoded, _) = decode_apply_full(rest).expect("decode");
        assert_eq!(decoded, value);
    }

    #[test]
    fn counts_aggregate_the_two_pipe_ends() {
        let mut value = fittings();
        value.end = FittingChoice::new(FittingKind::Bogen, 1);
        let counts = value.counts();
        assert_eq!(counts.len(), 1);
        assert_eq!(counts[0].kind, FittingKind::Bogen);
        assert_eq!(counts[0].count, 3);
    }

    #[test]
    fn stamp_extra_round_trips_fittings() {
        let mut stamp = pipe_stamp(&PipeParams::default(), None);
        let mut value = fittings();
        write_fittings_to_extra(&mut stamp.extra, &value);
        assert_eq!(pipe_fittings_from_stamp(&stamp), value);
        value.extra_equivalent_m = 0.0;
        value.start = FittingChoice::default();
        value.end = FittingChoice::default();
        write_fittings_to_extra(&mut stamp.extra, &value);
        assert_eq!(pipe_fittings_from_stamp(&stamp), value);
    }

    #[test]
    fn material_c_preset_custom_and_project_default_parse() {
        fn choice_default(row: &DialogRow, id: &str) -> usize {
            row.controls
                .iter()
                .find_map(|control| match control {
                    DialogControl::Choice {
                        id: found,
                        default_index,
                        ..
                    } if found == id => Some(*default_index),
                    _ => None,
                })
                .unwrap_or_else(|| panic!("no choice {id}"))
        }
        fn number_default(row: &DialogRow, id: &str) -> f64 {
            row.controls
                .iter()
                .find_map(|control| match control {
                    DialogControl::Number {
                        id: found, default, ..
                    } if found == id => Some(*default),
                    _ => None,
                })
                .unwrap_or_else(|| panic!("no number {id}"))
        }

        // No stored C: "project default" is selected and the field shows the
        // project default as its starting value.
        let row = hw_material_row(None, 120.0);
        assert_eq!(choice_default(&row, "hwmat"), 0);
        assert_eq!(number_default(&row, "c"), 120.0);

        // A stored C picks the first matching preset (steel = 120 for every
        // standard) or "custom" for a value no preset carries.
        assert_eq!(
            choice_default(&hw_material_row(Some(120.0), 120.0), "hwmat"),
            1
        );
        assert_eq!(
            choice_default(&hw_material_row(Some(135.0), 120.0), "hwmat"),
            HW_CUSTOM_INDEX
        );

        // Preset → its C, custom → the typed C, project default → `None`.
        let preset = HashMap::from([("hwmat".to_string(), choice_for(1))]);
        assert_eq!(hw_c_from_values(&preset, None), Some(120.0));
        let custom = HashMap::from([
            ("hwmat".to_string(), choice_for(HW_CUSTOM_INDEX)),
            ("c".to_string(), DialogValue::Number(135.0)),
        ]);
        assert_eq!(hw_c_from_values(&custom, None), Some(135.0));
        let default = HashMap::from([("hwmat".to_string(), choice_for(0))]);
        assert_eq!(hw_c_from_values(&default, Some(130.0)), None);
        // Without the row the typed value (else the current value) wins.
        assert_eq!(
            hw_c_from_values(
                &HashMap::from([("c".to_string(), DialogValue::Number(125.0))]),
                Some(130.0)
            ),
            Some(125.0)
        );
        assert_eq!(hw_c_from_values(&HashMap::new(), Some(130.0)), Some(130.0));
    }

    fn choice_for(index: usize) -> DialogValue {
        DialogValue::Choice {
            index,
            text: String::new(),
        }
    }

    #[test]
    fn c_factor_round_trips_payload_and_stamp_and_absent_is_project_default() {
        let params = PipeParams {
            roughness_mm: Some(0.5),
            c_factor: Some(150.0),
            ..PipeParams::default()
        };
        let payload =
            encode_apply_with_fittings(&params, &fittings(), &[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0]]);
        assert!(
            payload.contains("0.500000~c=150"),
            "the C shares the roughness field: {payload}"
        );
        let (_, rest) = payload.split_once(' ').expect("command name");
        let (decoded, _, _) = decode_apply_full(rest).expect("decode");
        assert_eq!(decoded.c_factor, Some(150.0));
        assert_eq!(decoded.roughness_mm, Some(0.5));

        let stamp = pipe_stamp(&params, None);
        assert_eq!(stamp.extra.get("c").map(String::as_str), Some("150.000000"));

        // No C = the project default: neither payload nor stamp carries a key.
        let default = PipeParams::default();
        let payload =
            encode_apply_with_fittings(&default, &fittings(), &[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0]]);
        assert!(!payload.contains("~c="), "{payload}");
        let (_, rest) = payload.split_once(' ').expect("command name");
        let (decoded, _, _) = decode_apply_full(rest).expect("decode");
        assert_eq!(decoded.c_factor, None);
        assert!(!pipe_stamp(&default, None).extra.contains_key("c"));
    }

    #[test]
    fn roughness_material_presets_and_custom_value_parse() {
        let current = PipeParams::default();
        let mut values = HashMap::new();
        values.insert(
            "material".to_string(),
            DialogValue::Choice {
                index: 2,
                text: String::new(),
            },
        );
        let next = pipe_params_from_values(&values, &current);
        assert!((next.roughness_mm.expect("preset") - 0.05).abs() < 1e-12);

        values.insert(
            "material".to_string(),
            DialogValue::Choice {
                index: ROUGHNESS_CUSTOM_INDEX,
                text: String::new(),
            },
        );
        values.insert("roughness".to_string(), DialogValue::Number(0.08));
        let next = pipe_params_from_values(&values, &current);
        assert!((next.roughness_mm.expect("custom") - 0.08).abs() < 1e-12);
    }

    #[test]
    fn roughness_survives_the_apply_payload_and_the_stamp() {
        let params = PipeParams {
            roughness_mm: Some(0.5),
            ..PipeParams::default()
        };
        let payload =
            encode_apply_with_fittings(&params, &fittings(), &[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0]]);
        let (_, rest) = payload.split_once(' ').expect("command name");
        let (decoded, _, _) = decode_apply_full(rest).expect("decode");
        assert_eq!(decoded.roughness_mm, Some(0.5));

        let stamp = pipe_stamp(&params, None);
        assert_eq!(stamp.extra.get("eps").map(String::as_str), Some("0.500000"));
        let mut extra = stamp.extra;
        write_roughness_to_extra(&mut extra, None);
        assert!(!extra.contains_key("eps"));
    }

    #[test]
    fn total_equivalent_length_is_the_table_value() {
        let table = spri_catalog::default_equivalent_table();
        let elbow = table
            .equivalent_length(50, FittingKind::Bogen)
            .expect("Bogen DN 50")
            .m();
        let tee = table
            .equivalent_length(50, FittingKind::TStueck)
            .expect("T DN 50")
            .m();
        let mut value = PipeFittings {
            start: FittingChoice::new(FittingKind::Bogen, 2),
            end: FittingChoice::new(FittingKind::TStueck, 1),
            extra_equivalent_m: 0.25,
            table_id: Some(2),
            automatic: true,
            custom: Vec::new(),
            reducer_equivalent_m: 0.0,
        };
        let project = spri_model::Project::new();
        let options = spri_calc::CalcOptions::default();
        let params = PipeParams::default();
        let total = value
            .total_equivalent_length_m(&project, &options, &params)
            .expect("DN 50 is in the table");
        assert!((total - (2.0 * elbow + tee + 0.25)).abs() < 1e-12);
        value.table_id = Some(999);
        let missing = PipeParams {
            dn_mm: 77,
            ..PipeParams::default()
        };
        assert!(value
            .total_equivalent_length_m(&project, &options, &missing)
            .is_none());
    }

    #[test]
    fn fitting_choices_are_none_elbow_bend_tee_plus_45_when_tabled() {
        let params = PipeParams::default();
        let kinds: Vec<Option<FittingKind>> = fitting_choices(&params)
            .into_iter()
            .map(|(kind, _)| kind)
            .collect();
        assert_eq!(
            kinds,
            vec![
                None,
                Some(FittingKind::Bogen),
                Some(FittingKind::Bogen45),
                Some(FittingKind::TStueck),
                Some(FittingKind::Winkel),
            ]
        );
        // No gate/check/valve/other/reducer in the end-fitting choice (D5).
        for kind in [
            FittingKind::Schieber,
            FittingKind::Klappe,
            FittingKind::Ventil,
            FittingKind::Sonstiges,
            FittingKind::Reducer,
        ] {
            assert!(!kinds.contains(&Some(kind)), "{kind:?} must not be offered");
        }
    }

    #[test]
    fn a_run_shares_the_number_and_numbers_its_segments() {
        let params = PipeParams {
            number: "R12".to_string(),
            remark: "Druckleitung".to_string(),
            ..PipeParams::default()
        };
        let extras: Vec<BTreeMap<String, String>> = (0..3)
            .map(|index| {
                let mut extra = BTreeMap::new();
                write_run_identity(&mut extra, &params, index);
                extra
            })
            .collect();
        for (index, extra) in extras.iter().enumerate() {
            let expected = (index + 1).to_string();
            assert_eq!(extra.get(EXTRA_NUMBER).map(String::as_str), Some("R12"));
            assert_eq!(
                extra.get(EXTRA_SUB_NUMBER).map(String::as_str),
                Some(expected.as_str()),
                "segment {index} sub-number"
            );
            assert_eq!(extra.get(EXTRA_IDENTITY_SET).map(String::as_str), Some("1"));
        }
        // The remark describes the run and is written once.
        assert_eq!(
            extras[0].get(EXTRA_REMARK).map(String::as_str),
            Some("Druckleitung")
        );
        assert!(!extras[1].contains_key(EXTRA_REMARK));
        assert!(!extras[2].contains_key(EXTRA_REMARK));

        // A typed sub-number starts the chain at that index.
        let from_three = PipeParams {
            number: "R12".to_string(),
            sub_number: "3".to_string(),
            ..PipeParams::default()
        };
        let mut extra = BTreeMap::new();
        write_run_identity(&mut extra, &from_three, 1);
        assert_eq!(extra.get(EXTRA_SUB_NUMBER).map(String::as_str), Some("4"));

        // Non-numeric legacy text is kept verbatim (reported by the check).
        let legacy_sub = PipeParams {
            number: "R7".to_string(),
            sub_number: "S2".to_string(),
            ..PipeParams::default()
        };
        let mut extra = BTreeMap::new();
        write_run_identity(&mut extra, &legacy_sub, 0);
        assert_eq!(extra.get(EXTRA_SUB_NUMBER).map(String::as_str), Some("S2"));
    }

    #[test]
    fn pipe_dialog_round_trips_number_sub_number_and_remark() {
        let current = PipeParams::default();
        let dialog = pipe_dialog_in(Units::Metric, &current);
        let ids: Vec<&str> = dialog
            .rows
            .iter()
            .flat_map(|row| row.controls.iter())
            .filter_map(|control| match control {
                DialogControl::Text { id, .. } => Some(id.as_str()),
                _ => None,
            })
            .collect();
        for id in ["pnum", "psub", "premark"] {
            assert!(ids.contains(&id), "pipe dialog is missing {id}");
        }

        let mut values = HashMap::new();
        values.insert("pnum".to_string(), DialogValue::Text("R7".to_string()));
        values.insert("psub".to_string(), DialogValue::Text("S2".to_string()));
        values.insert(
            "premark".to_string(),
            DialogValue::Text("Druckleitung".to_string()),
        );
        let next = pipe_params_from_values(&values, &current);
        assert_eq!(next.number, "R7");
        assert_eq!(next.sub_number, "S2");
        assert_eq!(next.remark, "Druckleitung");
    }

    #[test]
    fn pipe_identity_round_trips_payload_stamp_and_gather_hook() {
        let params = PipeParams {
            number: "R7".to_string(),
            sub_number: "S2".to_string(),
            remark: "Druckleitung".to_string(),
            ..PipeParams::default()
        };
        let payload =
            encode_apply_with_fittings(&params, &fittings(), &[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0]]);
        let (_, rest) = payload.split_once(' ').expect("command name");
        let (decoded, _, _) = decode_apply_full(rest).expect("decode");
        assert_eq!(decoded.number, "R7");
        assert_eq!(decoded.sub_number, "S2");
        assert_eq!(decoded.remark, "Druckleitung");

        let stamp = pipe_stamp(&params, None);
        assert_eq!(
            stamp.extra.get(EXTRA_NUMBER).map(String::as_str),
            Some("R7")
        );
        assert_eq!(
            stamp.extra.get(EXTRA_SUB_NUMBER).map(String::as_str),
            Some("S2")
        );
        assert_eq!(
            stamp.extra.get(EXTRA_REMARK).map(String::as_str),
            Some("Druckleitung")
        );

        let mut network = spri_model::Network::new();
        let node = spri_model::NodeId::new();
        let pipe_id = stamp.id;
        let mut pipe =
            spri_model::Pipe::new(pipe_id, "R1", node, node, spri_model::PipeRole::Strangrohr);
        pipe.number = "R1".to_string();
        network.pipes.insert(pipe.id, pipe);
        let found = [crate::persist::StampedEntity {
            handle: Handle::new(1),
            stamp: EntityStamp::Pipe(stamp),
        }];
        apply_stored_identity(&mut network, &found);
        let pipe = &network.pipes[&pipe_id];
        assert_eq!(pipe.number, "R7");
        assert_eq!(pipe.sub_number, "S2");
        assert_eq!(pipe.remark, "Druckleitung");
    }

    #[test]
    fn legacy_series_label_migrates_to_the_variant_id() {
        // Old stamps recorded the dialog label.
        let mut values = HashMap::new();
        values.insert(
            "series".to_string(),
            DialogValue::Text("Metric DIN 2448/2458 (DN)".to_string()),
        );
        let next = pipe_params_from_values(&values, &PipeParams::default());
        assert_eq!(next.series, "en10255");
    }
}
