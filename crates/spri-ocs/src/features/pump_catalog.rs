//! Pump catalog management in the plugin (Pumpenkatalog, `SPRI_PUMPCAT`).
//!
//! The dialog lists the pumps of the user catalog, adds/edits/deletes one pump,
//! imports a catalog (`PUMPKENN.dat` or native JSON) with the merge policies
//! skip/replace/rename (Überspringen/Ersetzen/Hinzufügen)
//! and exports JSON or `PUMPKENN.dat`.
//!
//!
//! The user catalog is not the built-in `PUMPKENN.dat`: it lives in
//! `~/.config/OpenSprink/pumps.json` (native JSON, schema v2) and is created
//! empty on first use. Curve points are edited in display units (**l/min** and
//! **bar** or **m** of water); the library ([`spri_catalog::pumps`]) stores SI
//! (m³/s, Pa) and validates the entry.
//!
//! The catalogue is one dialog that stays open ([`CatalogCommand`]): a manufacturer filter and
//! a search narrow the pump list, the selected pump's data and Q–H curve are shown at once, and
//! New / Copy / Edit / Delete / Import / Export switch the dialog to their page, which saves the
//! file and returns to the list with a status line. Choices and buttons act immediately
//! (`on_dialog_action`); typed text is read with the next button press.

use crate::i18n::{t, tf};
use crate::units::{unit_label, Quantity, Units};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use ocs_plugin_api::dialog::{
    DialogActionResponse, DialogControl, DialogDef, DialogEvent, DialogResponse, DialogRow,
    DialogValue, TextStyle,
};
use ocs_plugin_api::host::{CommandStep, HostApi, InteractiveCommand};
use spri_catalog::pumps::{
    pump_file, MergeAction, MergeConflict, MergePolicy, PumpCatalog, PumpCurvePoint, PumpEntry,
    PumpSource,
};
use spri_model::{Flow, Pressure, HEAD_BAR_PER_M};

use super::curve_svg::{pump_chart_control, PumpChart};
use super::{Feature, Group, Tool};

/// User catalog path relative to `$HOME`.
pub const USER_CATALOG_RELATIVE: &str = ".config/OpenSprink/pumps.json";

/// Minimum number of curve points a pump must have (library check and
///
pub const MIN_CURVE_POINTS: usize = 3;

/// Maximum number of curve points the plugin dialog edits.
pub const MAX_CURVE_POINTS: usize = 10;

/// The pump-catalog feature (ribbon group **Catalogs (Kataloge)**).
pub static FEATURE: Feature = Feature {
    name: "pump_catalog",
    commands: &[
        "SPRI_PUMPCAT",
        "SPRI_PUMPCAT_ADD",
        "SPRI_PUMPCAT_EDIT",
        "SPRI_PUMPCAT_DELETE",
        "SPRI_PUMPCAT_IMPORT",
        "SPRI_PUMPCAT_EXPORT",
    ],
    dispatch,
    tools: &[Tool {
        group: Group::Catalogs,
        command: "SPRI_PUMPCAT",
        label: "ribbon.pumpcat",
        icon: include_bytes!("../../icons/pump_catalog.svg"),
        large: false,
    }],
};

// ---------------------------------------------------------------------------
// User catalog storage
// ---------------------------------------------------------------------------

/// `$HOME/.config/OpenSprink/pumps.json`, or `None` when no home directory is
/// known.
pub fn user_catalog_path() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(|home| catalog_path_for_home(Path::new(&home)))
}

/// Catalog path for an explicit home directory (used by tests instead of
/// mutating the process environment).
pub fn catalog_path_for_home(home: &Path) -> PathBuf {
    home.join(USER_CATALOG_RELATIVE)
}

/// Read a user catalog, treating a missing file as an empty catalog.
pub fn load_catalog(path: &Path) -> Result<PumpCatalog, String> {
    match std::fs::read(path) {
        Ok(bytes) => read_catalog_bytes(&bytes),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(PumpCatalog::new()),
        Err(error) => Err(tf(
            "pcat.cannot_read",
            &[("display", &path.display()), ("error", &error)],
        )),
    }
}

/// Write the catalog as native JSON, creating parent directories.
pub fn save_catalog(path: &Path, catalog: &PumpCatalog) -> Result<(), String> {
    create_parent(path)?;
    let text = catalog.to_json().map_err(|error| error.to_string())?;
    std::fs::write(path, text).map_err(|error| {
        tf(
            "pcat.cannot_write",
            &[("display", &path.display()), ("error", &error)],
        )
    })
}

/// Read a catalog from either native JSON or `PUMPKENN.dat` bytes.
pub fn read_catalog_bytes(bytes: &[u8]) -> Result<PumpCatalog, String> {
    let body = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    match body
        .iter()
        .find(|byte| !byte.is_ascii_whitespace())
        .copied()
    {
        Some(b'{') => {
            let text = std::str::from_utf8(body)
                .map_err(|error| tf("pcat.catalog_json_is_not_utf", &[("error", &error)]))?;
            PumpCatalog::from_json(text).map_err(|error| error.to_string())
        }
        Some(b'[') => pump_file::read(bytes).map_err(|error| error.to_string()),
        _ => Err(t("pcat.not_a_pump_catalog").to_string()),
    }
}

/// Load the user catalog, creating an empty JSON file on first use.
///
/// Errors only when no home directory is known or the file cannot be written;
/// a malformed catalog is reported instead of being silently replaced.
pub fn load_or_create_user_catalog() -> Result<(PathBuf, PumpCatalog), String> {
    let path =
        user_catalog_path().ok_or_else(|| t("pcat.cannot_locate_the_user_catalog").to_string())?;
    let existed = path.is_file();
    let catalog = load_catalog(&path)?;
    if !existed {
        save_catalog(&path, &catalog)?;
    }
    Ok((path, catalog))
}

/// Best-effort user catalog for read-only consumers such as the supply dialog.
/// A missing or unreadable file yields an empty catalog.
pub fn load_user_catalog() -> PumpCatalog {
    user_catalog_path()
        .and_then(|path| load_catalog(&path).ok())
        .unwrap_or_default()
}

fn create_parent(path: &Path) -> Result<(), String> {
    let Some(parent) = path.parent() else {
        return Ok(());
    };
    if parent.as_os_str().is_empty() {
        return Ok(());
    }
    std::fs::create_dir_all(parent).map_err(|error| {
        tf(
            "pcat.cannot_create",
            &[("display", &parent.display()), ("error", &error)],
        )
    })
}

/// Write the catalog in the `PUMPKENN.dat` format.
pub fn export_dat(path: &Path, catalog: &PumpCatalog) -> Result<(), String> {
    create_parent(path)?;
    std::fs::write(path, pump_file::write(catalog)).map_err(|error| {
        tf(
            "pcat.cannot_write",
            &[("display", &path.display()), ("error", &error)],
        )
    })
}

/// Write the catalog in the native JSON format.
pub fn export_json(path: &Path, catalog: &PumpCatalog) -> Result<(), String> {
    save_catalog(path, catalog)
}

/// Import catalog bytes into `catalog` using `policy`; returns the id
/// conflicts.
pub fn import_bytes(
    catalog: &mut PumpCatalog,
    bytes: &[u8],
    policy: MergePolicy,
) -> Result<Vec<MergeConflict>, String> {
    let imported = read_catalog_bytes(bytes)?;
    let conflicts = catalog.merge(&imported, policy);
    clamp_active(catalog);
    Ok(conflicts)
}

fn clamp_active(catalog: &mut PumpCatalog) {
    catalog.active_index = if catalog.pumps.is_empty() {
        0
    } else {
        catalog.active_index.min(catalog.pumps.len() - 1)
    };
}

// ---------------------------------------------------------------------------
// Editing one pump
// ---------------------------------------------------------------------------

/// Display unit of the curve head (Förderhöhe).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeadUnit {
    /// Delivery pressure in the pressure unit of the display system: bar or
    /// psi.
    Bar,
    /// Head as a water column in the length unit of the display system: m or
    /// ft (converted with [`HEAD_BAR_PER_M`]).
    Metre,
}

impl HeadUnit {
    fn from_choice(index: usize) -> Self {
        if index == 1 {
            Self::Metre
        } else {
            Self::Bar
        }
    }

    fn choice_index(self) -> usize {
        match self {
            Self::Bar => 0,
            Self::Metre => 1,
        }
    }

    /// Convert a head value typed in `self` (display `units`) to bar.
    fn to_bar(self, units: Units, value: f64) -> f64 {
        match self {
            Self::Bar => units.from_display(Quantity::Pressure, value),
            Self::Metre => units.from_display(Quantity::Length, value) * HEAD_BAR_PER_M,
        }
    }

    /// Convert a pressure in bar to a value in `self` (display `units`).
    fn display_from_bar(self, units: Units, bar: f64) -> f64 {
        match self {
            Self::Bar => units.to_display(Quantity::Pressure, bar),
            Self::Metre => units.to_display(Quantity::Length, bar / HEAD_BAR_PER_M),
        }
    }

    /// Unit symbol of the head column in display `units`.
    fn unit(self, units: Units) -> &'static str {
        match self {
            Self::Bar => units.unit(Quantity::Pressure),
            Self::Metre => units.unit(Quantity::Length),
        }
    }
}

/// The dialog fields of one pump (add or edit).
#[derive(Debug, Clone, PartialEq)]
pub struct PumpDraft {
    /// Existing id, or `None` for a new pump (the next free id is assigned).
    pub id: Option<u32>,
    /// Pump name (`Name_0`, Pumpenname).
    pub name: String,
    /// Manufacturer (JSON enrichment; derived from the group label on legacy
    /// import).
    pub manufacturer: String,
    /// Notes / approval no. (`Name2_0`).
    pub notes: String,
    /// Nominal speed in 1/min (rpm).
    pub speed_rpm: Option<f64>,
    /// Display unit the curve points are edited in.
    pub head_unit: HeadUnit,
    /// Curve points `(Q l/min, H bar)`; always bar, ascending flow.
    pub curve_lpm_bar: Vec<(f64, f64)>,
    /// Rated flow (Nennförderstrom, the catalogue's duty point `Z_01`), l/min; `None` = not set.
    pub rated_flow_lpm: Option<f64>,
}

/// A blank draft for a new pump.
pub fn new_draft() -> PumpDraft {
    PumpDraft {
        id: None,
        name: String::new(),
        manufacturer: String::new(),
        notes: String::new(),
        speed_rpm: None,
        head_unit: HeadUnit::Bar,
        curve_lpm_bar: vec![(0.0, 4.0), (500.0, 3.5), (1000.0, 3.0)],
        rated_flow_lpm: None,
    }
}

/// Build a draft from an existing catalog entry (all points, no solver
/// truncation).
pub fn draft_from_entry(entry: &PumpEntry) -> PumpDraft {
    PumpDraft {
        id: Some(entry.id),
        name: entry.notes.clone(),
        manufacturer: entry.manufacturer.clone().unwrap_or_default(),
        notes: entry.approval.clone(),
        speed_rpm: entry.speed_rpm,
        head_unit: HeadUnit::Bar,
        curve_lpm_bar: entry
            .curve
            .iter()
            .map(|point| (point.flow.l_min(), point.pressure.bar()))
            .collect(),
        rated_flow_lpm: Some(entry.duty_point.flow.l_min()).filter(|flow| *flow > 0.0),
    }
}

/// The next unused pump id (max + 1).
pub fn next_id(catalog: &PumpCatalog) -> u32 {
    catalog
        .pumps
        .iter()
        .map(|pump| pump.id)
        .max()
        .unwrap_or(0)
        .saturating_add(1)
}

/// Add a new pump or replace the entry named by [`PumpDraft::id`], validating
/// with the catalog library (≥ 3 points, increasing flow, finite values, …).
pub fn upsert_pump(catalog: &mut PumpCatalog, draft: &PumpDraft) -> Result<PumpEntry, String> {
    if catalog.groups.is_empty() {
        // A catalog always needs at least the `G_00 = Alle` group for a new
        // pump's `group_nr = 0`.
        catalog.groups.push("Alle".to_string());
    }
    if !(MIN_CURVE_POINTS..=MAX_CURVE_POINTS).contains(&draft.curve_lpm_bar.len()) {
        return Err(tf(
            "pcat.a_pump_needs_curve_points",
            &[
                ("MIN_CURVE_POINTS", &MIN_CURVE_POINTS),
                ("MAX_CURVE_POINTS", &MAX_CURVE_POINTS),
                ("count", &draft.curve_lpm_bar.len()),
            ],
        ));
    }
    if draft.name.trim().is_empty() {
        return Err(t("pcat.the_pump_name_must_not").to_string());
    }
    let existing = draft.id.and_then(|id| catalog.get(id)).cloned();
    let entry = entry_from_draft(catalog, draft, existing.as_ref())?;
    match existing {
        Some(_) => catalog
            .replace(entry.clone())
            .map_err(|error| error.to_string())?,
        None => catalog
            .add(entry.clone())
            .map_err(|error| error.to_string())?,
    }
    clamp_active(catalog);
    Ok(entry)
}

/// Remove a pump by id, validating through the library.
pub fn delete_pump(catalog: &mut PumpCatalog, id: u32) -> Result<PumpEntry, String> {
    let entry = catalog.remove(id).map_err(|error| error.to_string())?;
    clamp_active(catalog);
    Ok(entry)
}

fn entry_from_draft(
    catalog: &PumpCatalog,
    draft: &PumpDraft,
    existing: Option<&PumpEntry>,
) -> Result<PumpEntry, String> {
    if draft.name.contains('\n') || draft.name.contains('\r') {
        return Err(t("pcat.the_pump_name_must_be").to_string());
    }
    if draft.notes.contains('\n') || draft.notes.contains('\r') {
        return Err(t("pcat.the_notes_must_be_a").to_string());
    }
    let curve: Vec<PumpCurvePoint> = draft
        .curve_lpm_bar
        .iter()
        .map(|(flow_lpm, pressure_bar)| PumpCurvePoint {
            flow: Flow::from_l_min(*flow_lpm),
            pressure: Pressure::from_bar(*pressure_bar),
        })
        .collect();
    let mut entry = match existing {
        Some(entry) => {
            let mut entry = entry.clone();
            entry.curve = curve;
            entry
        }
        None => {
            let id = draft.id.unwrap_or_else(|| next_id(catalog));
            let mut entry = PumpEntry::new(id, draft.name.trim(), curve);
            entry.group_nr = 0;
            entry
        }
    };
    entry.notes = draft.name.trim().to_string();
    entry.approval = draft.notes.trim().to_string();
    entry.duty_point.flow = Flow::from_l_min(
        draft
            .rated_flow_lpm
            .filter(|flow| flow.is_finite() && *flow > 0.0)
            .unwrap_or(0.0),
    );
    entry.manufacturer = non_empty(&draft.manufacturer);
    entry.speed_rpm = draft.speed_rpm.filter(|speed| *speed > 0.0);
    Ok(entry)
}

fn non_empty(text: &str) -> Option<String> {
    let trimmed = text.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

// ---------------------------------------------------------------------------
// File operations (the catalogue browser calls these and shows the outcome)
// ---------------------------------------------------------------------------

/// Format of an exported catalogue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportFormat {
    /// Native JSON (lossless).
    Json,
    /// `PUMPKENN.dat`.
    Dat,
}

/// Import `source` into the catalogue at `path` with `policy`; the status line on success.
pub fn import_file(path: &Path, source: &Path, policy: MergePolicy) -> Result<String, String> {
    let bytes = std::fs::read(source).map_err(|error| {
        tf(
            "pcat.cannot_read",
            &[("display", &source.display()), ("error", &error)],
        )
    })?;
    let mut catalog = load_catalog(path)?;
    let before = catalog.pumps.len();
    let conflicts = import_bytes(&mut catalog, &bytes, policy)?;
    save_catalog(path, &catalog)?;
    let mut status = tf(
        "pcat.status_imported",
        &[
            ("added", &(catalog.pumps.len().saturating_sub(before))),
            ("file", &file_name(source)),
            ("conflicts", &conflicts.len()),
            ("policy", &policy_label(policy)),
        ],
    );
    for conflict in conflicts.iter().take(5) {
        status.push_str(&format!(
            "\n{} — {}: {}",
            conflict.id,
            conflict.name,
            merge_action_label(conflict.action)
        ));
    }
    Ok(status)
}

/// Export the catalogue at `path` to `target` (extension fixed to the format); the status line.
pub fn export_file(path: &Path, target: &Path, format: ExportFormat) -> Result<String, String> {
    let catalog = load_catalog(path)?;
    let target = with_extension(target, format);
    match format {
        ExportFormat::Json => export_json(&target, &catalog)?,
        ExportFormat::Dat => export_dat(&target, &catalog)?,
    }
    Ok(tf(
        "pcat.status_exported",
        &[("count", &catalog.pumps.len()), ("file", &target.display())],
    ))
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

fn with_extension(path: &Path, format: ExportFormat) -> PathBuf {
    let expected = match format {
        ExportFormat::Json => "json",
        ExportFormat::Dat => "dat",
    };
    match path.extension().and_then(|extension| extension.to_str()) {
        Some(extension) if extension.eq_ignore_ascii_case(expected) => path.to_path_buf(),
        _ => path.with_extension(expected),
    }
}

fn policy_label(policy: MergePolicy) -> &'static str {
    match policy {
        MergePolicy::Skip => t("pcat.skip"),
        MergePolicy::Replace => t("pcat.replace"),
        MergePolicy::Rename => t("pcat.rename"),
    }
}

fn merge_action_label(action: MergeAction) -> String {
    match action {
        MergeAction::Skip => t("pcat.skipped").to_string(),
        MergeAction::Replace => t("pcat.replaced").to_string(),
        MergeAction::Rename { new_id } => tf("pcat.renamed_to_id", &[("new_id", &new_id)]),
    }
}

// ---------------------------------------------------------------------------
// Command dispatch
// ---------------------------------------------------------------------------

/// Dispatch a `SPRI_PUMPCAT*` command line. `SPRI_PUMPCAT` opens the catalogue; the other
/// commands open it on a page (`_ADD`, `_EDIT n`, `_DELETE n` with the 0-based index,
/// `_IMPORT`, `_EXPORT`).
pub fn dispatch(host: &mut dyn HostApi, cmd: &str) -> bool {
    let mut tokens = cmd.split_whitespace();
    let Some(command) = tokens.next() else {
        return false;
    };
    let index = tokens.next().and_then(|token| token.parse::<usize>().ok());
    let start = match command {
        "SPRI_PUMPCAT" => Start::Browse,
        "SPRI_PUMPCAT_ADD" => Start::New,
        "SPRI_PUMPCAT_EDIT" => Start::Edit(index),
        "SPRI_PUMPCAT_DELETE" => Start::Delete(index),
        "SPRI_PUMPCAT_IMPORT" => Start::Import,
        "SPRI_PUMPCAT_EXPORT" => Start::Export,
        _ => return false,
    };
    match load_or_create_user_catalog() {
        Ok((path, catalog)) => {
            let mut command = CatalogCommand::new(path, catalog, crate::units::current());
            command.start(start);
            crate::interactive::start(host, Box::new(command));
        }
        Err(error) => host.push_error(&format!("SPRI_PUMPCAT: {error}")),
    }
    true
}

/// The page a `SPRI_PUMPCAT*` command opens on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Start {
    Browse,
    New,
    Edit(Option<usize>),
    Delete(Option<usize>),
    Import,
    Export,
}

// ---------------------------------------------------------------------------
// The catalogue browser
// ---------------------------------------------------------------------------

/// Raw contents of the add/edit page, kept as typed so a failed save shows them again.
#[derive(Debug, Clone, PartialEq)]
struct Form {
    /// Id of the edited pump; `None` for a new pump or a copy.
    id: Option<u32>,
    name: String,
    manufacturer: String,
    notes: String,
    speed: f64,
    head_unit: HeadUnit,
    /// Curve rows as typed, in the display units and [`Form::head_unit`].
    rows: Vec<Vec<String>>,
    source: Option<PumpSource>,
    /// Rated flow in display units; 0 = not set.
    rated: f64,
}

impl Form {
    fn from_draft(units: Units, draft: &PumpDraft, source: Option<PumpSource>) -> Self {
        Self {
            id: draft.id,
            name: draft.name.clone(),
            manufacturer: draft.manufacturer.clone(),
            notes: draft.notes.clone(),
            speed: draft.speed_rpm.unwrap_or(0.0),
            head_unit: draft.head_unit,
            rows: rows_in(units, draft.head_unit, &draft.curve_lpm_bar),
            source,
            rated: units.to_display(Quantity::Flow, draft.rated_flow_lpm.unwrap_or(0.0)),
        }
    }

    /// Take the typed values of the open page.
    fn read(&mut self, values: &HashMap<String, DialogValue>) {
        if let Some(text) = text_value(values, "name") {
            self.name = text.to_string();
        }
        if let Some(text) = text_value(values, "manufacturer") {
            self.manufacturer = text.to_string();
        }
        if let Some(text) = text_value(values, "notes") {
            self.notes = text.to_string();
        }
        if let Some(speed) = number_value(values, "speed") {
            self.speed = speed;
        }
        if let Some(rated) = number_value(values, "rated") {
            self.rated = rated;
        }
        if let Some(DialogValue::Table(rows)) = values.get("points") {
            self.rows = rows.clone();
        }
    }

    /// The curve rows that parse, as `(Q l/min, H bar)` (for the preview).
    fn preview_curve(&self, units: Units) -> Vec<(f64, f64)> {
        parse_rows(units, self.head_unit, &self.rows)
    }
}

/// Curve points as dialog rows in the display `units` and `head_unit`.
fn rows_in(units: Units, head_unit: HeadUnit, curve_lpm_bar: &[(f64, f64)]) -> Vec<Vec<String>> {
    curve_lpm_bar
        .iter()
        .map(|(flow, pressure)| {
            vec![
                trim_number(units.to_display(Quantity::Flow, *flow)),
                trim_number(head_unit.display_from_bar(units, *pressure)),
            ]
        })
        .collect()
}

/// A number with up to three decimals and no trailing zeros.
fn trim_number(value: f64) -> String {
    let text = format!("{value:.3}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text == "-0" {
        "0".to_string()
    } else {
        text.to_string()
    }
}

/// The rows that parse as two non-negative numbers, converted to `(l/min, bar)`.
fn parse_rows(units: Units, head_unit: HeadUnit, rows: &[Vec<String>]) -> Vec<(f64, f64)> {
    rows.iter()
        .filter_map(|row| {
            let flow = crate::units::parse_number(row.first()?)?;
            let head = crate::units::parse_number(row.get(1)?)?;
            (flow.is_finite() && head.is_finite() && flow >= 0.0 && head >= 0.0).then(|| {
                (
                    units.from_display(Quantity::Flow, flow),
                    head_unit.to_bar(units, head),
                )
            })
        })
        .collect()
}

/// What the dialog shows.
#[derive(Debug, Clone, PartialEq)]
enum Page {
    /// Filter, list, details and curve of the selected pump, and the action buttons.
    Browse,
    /// Add (no id), copy or edit one pump.
    Edit(Box<Form>),
    /// Confirm deleting the pump with this id.
    Delete(u32),
    /// Import a catalogue file.
    Import,
    /// Export the catalogue.
    Export,
}

/// A status line shown at the top of the dialog.
#[derive(Debug, Clone, PartialEq)]
struct Status {
    text: String,
    error: bool,
}

/// The pump catalogue (Pumpenkatalog): one dialog that stays open. The browse page narrows the
/// list by manufacturer and a search text, shows the selected pump's data and Q–H curve, and
/// has the New / Copy / Edit / Delete / Import / Export buttons; those switch the dialog to
/// their own page, which saves to the catalogue file and comes back to the list.
pub struct CatalogCommand {
    path: PathBuf,
    catalog: PumpCatalog,
    units: Units,
    /// Index into [`CatalogCommand::manufacturers`]; 0 = all.
    manufacturer: usize,
    search: String,
    /// Show only favourites.
    favourites_only: bool,
    /// Duty-point search `(Q l/min, H bar)`: only pumps that reach it, by margin.
    duty: Option<(f64, f64)>,
    /// Id of the selected pump.
    selected: Option<u32>,
    page: Page,
    status: Option<Status>,
}

impl CatalogCommand {
    /// The catalogue stored at `path` (already loaded as `catalog`), shown in `units`.
    pub fn new(path: PathBuf, catalog: PumpCatalog, units: Units) -> Self {
        let selected = catalog
            .pumps
            .get(catalog.active_index)
            .or(catalog.pumps.first())
            .map(|pump| pump.id);
        Self {
            path,
            catalog,
            units,
            manufacturer: 0,
            search: String::new(),
            favourites_only: false,
            duty: None,
            selected,
            page: Page::Browse,
            status: None,
        }
    }

    /// Open on the page a command asked for.
    pub fn start(&mut self, start: Start) {
        match start {
            Start::Browse => {}
            Start::New => self.page = self.new_page(),
            Start::Edit(index) | Start::Delete(index) => {
                let Some(pump) = index.and_then(|index| self.catalog.pumps.get(index)) else {
                    self.set_error(t("pcat.select_a_pump_first_edit"));
                    return;
                };
                self.selected = Some(pump.id);
                self.page = match start {
                    Start::Edit(_) => self.edit_page(pump.id, false),
                    _ => Page::Delete(pump.id),
                };
            }
            Start::Import => self.page = Page::Import,
            Start::Export => self.page = Page::Export,
        }
    }

    fn set_error(&mut self, text: impl Into<String>) {
        self.status = Some(Status {
            text: text.into(),
            error: true,
        });
    }

    fn set_info(&mut self, text: impl Into<String>) {
        self.status = Some(Status {
            text: text.into(),
            error: false,
        });
    }

    /// Manufacturer names in the catalogue, sorted, with their pump counts.
    fn manufacturers(&self) -> Vec<(String, usize)> {
        let mut counts: std::collections::BTreeMap<String, usize> = Default::default();
        for pump in &self.catalog.pumps {
            *counts.entry(manufacturer_of(pump)).or_default() += 1;
        }
        counts.into_iter().collect()
    }

    /// The pumps the filter shows: catalogue order, or by margin for a duty-point search.
    fn filtered(&self) -> Vec<&PumpEntry> {
        let base = self.filtered_base();
        let Some((flow, head)) = self.duty else {
            return base;
        };
        let choices: Vec<crate::draw::supply::PumpChoice> = base
            .iter()
            .map(|pump| crate::draw::supply::PumpChoice {
                id: pump.id.to_string(),
                name: pump.notes.clone(),
                group: String::new(),
                points_lpm_bar: pump.curve_points_l_min_bar(),
            })
            .filter(|choice| choice.points_lpm_bar.len() >= 2)
            .collect();
        crate::features::pump::matching_ids(&choices, flow, head)
            .into_iter()
            .filter_map(|(id, _)| base.iter().find(|pump| pump.id.to_string() == id).copied())
            .collect()
    }

    /// Margin (bar) of `pump` at the duty-point search, if one is active.
    fn duty_margin(&self, pump: &PumpEntry) -> Option<f64> {
        let (flow, head) = self.duty?;
        let choice = crate::draw::supply::PumpChoice {
            id: pump.id.to_string(),
            name: String::new(),
            group: String::new(),
            points_lpm_bar: pump.curve_points_l_min_bar(),
        };
        crate::features::pump::matching_ids(&[choice], flow, head)
            .first()
            .map(|(_, margin)| *margin)
    }

    /// The pumps the manufacturer, favourite and text filters show, in catalogue order.
    fn filtered_base(&self) -> Vec<&PumpEntry> {
        let manufacturer = self.manufacturer.checked_sub(1).and_then(|index| {
            self.manufacturers()
                .get(index)
                .map(|(name, _)| name.clone())
        });
        let words: Vec<String> = self
            .search
            .split_whitespace()
            .map(str::to_lowercase)
            .collect();
        self.catalog
            .pumps
            .iter()
            .filter(|pump| {
                manufacturer
                    .as_ref()
                    .map_or(true, |name| &manufacturer_of(pump) == name)
            })
            .filter(|pump| !self.favourites_only || pump.favourite)
            .filter(|pump| {
                let haystack = format!(
                    "{} {} {} {}",
                    pump.id,
                    pump.notes,
                    pump.manufacturer.as_deref().unwrap_or(""),
                    pump.approval
                )
                .to_lowercase();
                words.iter().all(|word| haystack.contains(word))
            })
            .collect()
    }

    /// The selected pump if the filter shows it, else the first shown pump.
    fn shown_selection(&self) -> Option<&PumpEntry> {
        let filtered = self.filtered();
        filtered
            .iter()
            .find(|pump| Some(pump.id) == self.selected)
            .or(filtered.first())
            .copied()
    }

    fn pump(&self, id: u32) -> Option<&PumpEntry> {
        self.catalog.get(id)
    }

    fn new_page(&self) -> Page {
        Page::Edit(Box::new(Form::from_draft(self.units, &new_draft(), None)))
    }

    fn edit_page(&self, id: u32, copy: bool) -> Page {
        let Some(pump) = self.pump(id) else {
            return Page::Browse;
        };
        let mut draft = draft_from_entry(pump);
        let mut source = pump.source.clone();
        if copy {
            draft.id = None;
            draft.name = tf("pcat.copy_of", &[("name", &draft.name)]);
            source = None;
        }
        Page::Edit(Box::new(Form::from_draft(self.units, &draft, source)))
    }

    /// The dialog of the current page.
    pub fn dialog(&self) -> DialogDef {
        let dialog = match &self.page {
            Page::Browse => self.browse_dialog(),
            Page::Edit(form) => self.edit_dialog(form),
            Page::Delete(id) => self.delete_dialog(*id),
            Page::Import => import_dialog(),
            Page::Export => export_dialog(&self.path),
        };
        match &self.status {
            Some(status) => {
                let mut dialog = dialog;
                dialog.rows.insert(
                    0,
                    DialogRow::single(DialogControl::StyledText {
                        text: status.text.clone(),
                        style: if status.error {
                            TextStyle::Danger
                        } else {
                            TextStyle::Success
                        },
                        align_h: None,
                    }),
                );
                dialog
            }
            None => dialog,
        }
    }

    fn browse_dialog(&self) -> DialogDef {
        let units = self.units;
        let mut dialog = DialogDef::new(t("pcat.pump_catalog"))
            .width(780.0)
            .submit_label(t("pcat.close"))
            .cancel_label("");
        let manufacturers = self.manufacturers();
        let mut options = vec![tf(
            "pcat.all_manufacturers",
            &[("count", &self.catalog.pumps.len())],
        )];
        options.extend(
            manufacturers
                .iter()
                .map(|(name, count)| format!("{name} ({count})")),
        );
        dialog = dialog.with_row(DialogRow::new(vec![
            DialogControl::Choice {
                id: "manufacturer".to_string(),
                label: t("pcat.manufacturer").to_string(),
                options,
                default_index: self.manufacturer.min(manufacturers.len()),
            },
            DialogControl::Text {
                id: "search".to_string(),
                label: t("pcat.search").to_string(),
                default: self.search.clone(),
            },
            DialogControl::Checkbox {
                id: "favourites".to_string(),
                label: t("pcat.favourites_only").to_string(),
                default: self.favourites_only,
            },
            DialogControl::Button {
                id: "find".to_string(),
                label: t("pcat.find").to_string(),
                action: None,
                align_h: None,
                width: None,
            },
        ]));
        let (duty_flow, duty_head) = self.duty.unwrap_or((0.0, 0.0));
        dialog = dialog.with_row(DialogRow::new(vec![
            DialogControl::Number {
                id: "duty_q".to_string(),
                label: unit_label("pcat.duty_q", units, Quantity::Flow),
                default: units.to_display(Quantity::Flow, duty_flow),
                min: Some(0.0),
                max: None,
                step: Some(50.0),
            },
            DialogControl::Number {
                id: "duty_h".to_string(),
                label: unit_label("pcat.duty_h", units, Quantity::Pressure),
                default: units.to_display(Quantity::Pressure, duty_head),
                min: Some(0.0),
                max: None,
                step: Some(0.1),
            },
            button("duty_search", t("pcat.duty_search")),
            button("duty_clear", t("pcat.duty_clear")),
        ]));
        let filtered = self.filtered();
        let shown = self.shown_selection();
        if self.catalog.pumps.is_empty() {
            dialog = dialog.with_control(DialogControl::InfoText {
                text: t("pcat.empty_catalog").to_string(),
                align_h: None,
            });
        } else if filtered.is_empty() {
            dialog = dialog.with_control(DialogControl::InfoText {
                text: t("pcat.no_match").to_string(),
                align_h: None,
            });
        } else {
            dialog = dialog.with_control(DialogControl::Choice {
                id: "pump".to_string(),
                label: tf(
                    "pcat.pump_of",
                    &[
                        ("shown", &filtered.len()),
                        ("total", &self.catalog.pumps.len()),
                    ],
                ),
                options: filtered
                    .iter()
                    .map(|pump| match self.duty_margin(pump) {
                        Some(margin) => format!(
                            "{} · Δ {:+.2} {}",
                            pump_label(pump),
                            units.to_display(Quantity::Pressure, margin),
                            units.unit(Quantity::Pressure)
                        ),
                        None => pump_label(pump),
                    })
                    .collect(),
                default_index: shown
                    .and_then(|pump| filtered.iter().position(|other| other.id == pump.id))
                    .unwrap_or(0),
            });
        }
        if let Some(pump) = shown {
            dialog = dialog.with_control(DialogControl::StyledText {
                text: display_name(pump),
                style: TextStyle::Heading,
                align_h: None,
            });
            dialog = dialog.with_control(DialogControl::InfoText {
                text: details_line(units, pump),
                align_h: None,
            });
            if let Some(source) = &pump.source {
                dialog = dialog.with_control(DialogControl::InfoText {
                    text: citation(source),
                    align_h: None,
                });
            }
            let curve = curve_of(pump);
            dialog = dialog.with_control(pump_chart_control(
                "curve",
                units,
                &PumpChart {
                    curve: &curve,
                    rated: Some(pump.duty_point.flow.l_min()),
                    duty: self.duty,
                    ..Default::default()
                },
            ));
            dialog = dialog.with_control(DialogControl::Table {
                id: "points".to_string(),
                label: None,
                headers: vec![
                    unit_label("pcat.q_l_min", units, Quantity::Flow),
                    format!("H ({})", units.unit(Quantity::Pressure)),
                ],
                rows: curve
                    .iter()
                    .map(|(flow, head)| {
                        vec![
                            units.format_value(Quantity::Flow, *flow, 1),
                            units.format_value(Quantity::Pressure, *head, 3),
                        ]
                    })
                    .collect(),
                allow_add: false,
                allow_delete: false,
            });
        }
        let has_pump = shown.is_some();
        let mut buttons = vec![button("new", t("pcat.new"))];
        if has_pump {
            let favourite = shown.is_some_and(|pump| pump.favourite);
            buttons.push(button(
                "favourite",
                if favourite {
                    t("pcat.unmark_favourite")
                } else {
                    t("pcat.mark_favourite")
                },
            ));
            buttons.push(button("copy", t("pcat.copy")));
            buttons.push(button("edit", t("pcat.edit")));
            buttons.push(button("delete", t("pcat.delete_button")));
        }
        buttons.push(button("import", t("pcat.import")));
        buttons.push(button("export", t("pcat.export")));
        dialog.with_row(DialogRow::new(buttons))
    }

    fn edit_dialog(&self, form: &Form) -> DialogDef {
        let units = self.units;
        let title = if form.id.is_some() {
            t("pcat.edit_pump")
        } else {
            t("pcat.add_pump")
        };
        let mut dialog = DialogDef::new(title)
            .width(720.0)
            .submit_label(t("pcat.save"))
            .cancel_label(t("pcat.back"));
        dialog = dialog
            .with_control(DialogControl::Text {
                id: "name".to_string(),
                label: t("pcat.pump_name").to_string(),
                default: form.name.clone(),
            })
            .with_control(DialogControl::Text {
                id: "manufacturer".to_string(),
                label: t("pcat.manufacturer").to_string(),
                default: form.manufacturer.clone(),
            })
            .with_control(DialogControl::Text {
                id: "notes".to_string(),
                label: t("pcat.notes_approval_no_name2_0").to_string(),
                default: form.notes.clone(),
            });
        if let Some(source) = &form.source {
            // Read-only citation: the record came from a public manufacturer document; the
            // citation itself is never edited here.
            dialog = dialog.with_control(DialogControl::InfoText {
                text: citation(source),
                align_h: None,
            });
        }
        dialog = dialog
            .with_control(DialogControl::Number {
                id: "speed".to_string(),
                label: tf(
                    "pcat.nominal_speed_1_min_0",
                    &[("unit", &speed_unit(units))],
                ),
                default: form.speed,
                min: Some(0.0),
                max: None,
                step: Some(10.0),
            })
            .with_control(DialogControl::Number {
                id: "rated".to_string(),
                label: unit_label("pcat.rated_flow", units, Quantity::Flow),
                default: form.rated,
                min: Some(0.0),
                max: None,
                step: Some(10.0),
            })
            .with_control(DialogControl::Choice {
                id: "head_unit".to_string(),
                label: t("pcat.head_unit").to_string(),
                options: vec![
                    units.unit(Quantity::Pressure).to_string(),
                    match units {
                        Units::Metric => t("pcat.m_water_column_m_ws"),
                        Units::Us => t("pcat.ft_water_column_ft_wc"),
                    }
                    .to_string(),
                ],
                default_index: form.head_unit.choice_index(),
            });
        let curve = form.preview_curve(units);
        dialog = dialog.with_control(pump_chart_control(
            "curve",
            units,
            &PumpChart {
                curve: &curve,
                rated: Some(units.from_display(Quantity::Flow, form.rated)),
                ..Default::default()
            },
        ));
        dialog = dialog.with_control(DialogControl::Table {
            id: "points".to_string(),
            label: Some(tf(
                "pcat.curve_points_q_l_min",
                &[
                    ("MIN_CURVE_POINTS", &MIN_CURVE_POINTS),
                    ("MAX_CURVE_POINTS", &MAX_CURVE_POINTS),
                ],
            )),
            headers: vec![
                unit_label("pcat.q_l_min", units, Quantity::Flow),
                format!("H ({})", form.head_unit.unit(units)),
            ],
            rows: form.rows.clone(),
            allow_add: true,
            allow_delete: true,
        });
        dialog
            .with_row(DialogRow::new(vec![button(
                "redraw",
                t("pcat.update_curve"),
            )]))
            .with_control(DialogControl::InfoText {
                text: t("pcat.curve_hint").to_string(),
                align_h: None,
            })
    }

    fn delete_dialog(&self, id: u32) -> DialogDef {
        let mut dialog = DialogDef::new(t("pcat.delete_pump"))
            .width(560.0)
            .submit_label(t("pcat.delete"))
            .cancel_label(t("pcat.back"));
        if let Some(pump) = self.pump(id) {
            dialog = dialog.with_control(DialogControl::StyledText {
                text: tf(
                    "pcat.delete_pump_with_curve_point",
                    &[
                        ("id", &pump.id),
                        ("notes", &display_name(pump)),
                        ("count", &pump.curve.len()),
                    ],
                ),
                style: TextStyle::Warning,
                align_h: None,
            });
            let curve = curve_of(pump);
            dialog = dialog.with_control(pump_chart_control(
                "curve",
                self.units,
                &PumpChart {
                    curve: &curve,
                    ..Default::default()
                },
            ));
        }
        dialog
    }

    /// Back to the list, keeping the filter, with `status`.
    fn browse(&mut self) {
        self.page = Page::Browse;
    }

    /// Reload the catalogue from its file (after a change was saved there).
    fn reload(&mut self) {
        match load_catalog(&self.path) {
            Ok(catalog) => self.catalog = catalog,
            Err(error) => self.set_error(error),
        }
    }

    /// Save the edit page; on success back to the list with the pump selected.
    fn save(&mut self, form: &Form) -> bool {
        let values = form_values(form);
        let fallback = PumpDraft {
            id: form.id,
            ..new_draft()
        };
        let result = draft_from_values_in(self.units, &values, &fallback).and_then(|draft| {
            let mut catalog = load_catalog(&self.path)?;
            let entry = upsert_pump(&mut catalog, &draft)?;
            save_catalog(&self.path, &catalog)?;
            Ok(entry)
        });
        match result {
            Ok(entry) => {
                self.reload();
                self.selected = Some(entry.id);
                self.search.clear();
                self.manufacturer = 0;
                self.set_info(tf(
                    "pcat.status_saved",
                    &[
                        ("name", &display_name(&entry)),
                        ("count", &entry.curve.len()),
                    ],
                ));
                self.browse();
                true
            }
            Err(error) => {
                self.set_error(error);
                false
            }
        }
    }

    fn delete(&mut self, id: u32) {
        let result = load_catalog(&self.path).and_then(|mut catalog| {
            let entry = delete_pump(&mut catalog, id)?;
            save_catalog(&self.path, &catalog)?;
            Ok(entry)
        });
        match result {
            Ok(entry) => {
                self.reload();
                self.selected = None;
                self.set_info(tf(
                    "pcat.status_deleted",
                    &[("name", &display_name(&entry))],
                ));
            }
            Err(error) => self.set_error(error),
        }
        self.browse();
    }

    fn import(&mut self, values: &HashMap<String, DialogValue>) -> bool {
        let file = file_value(values, "file").unwrap_or_default();
        if file.trim().is_empty() {
            self.set_error(t("pcat.choose_a_catalog_file_to"));
            return false;
        }
        let policy = match choice_value(values, "policy").unwrap_or(0) {
            1 => MergePolicy::Replace,
            2 => MergePolicy::Rename,
            _ => MergePolicy::Skip,
        };
        match import_file(&self.path, Path::new(file.trim()), policy) {
            Ok(status) => {
                self.reload();
                self.set_info(status);
                self.browse();
                true
            }
            Err(error) => {
                self.set_error(error);
                false
            }
        }
    }

    fn export(&mut self, values: &HashMap<String, DialogValue>) -> bool {
        let file = file_value(values, "file").unwrap_or_default();
        if file.trim().is_empty() {
            self.set_error(t("pcat.choose_a_target_file_to"));
            return false;
        }
        let format = if choice_value(values, "format").unwrap_or(0) == 1 {
            ExportFormat::Dat
        } else {
            ExportFormat::Json
        };
        match export_file(&self.path, Path::new(file.trim()), format) {
            Ok(status) => {
                self.set_info(status);
                self.browse();
                true
            }
            Err(error) => {
                self.set_error(error);
                false
            }
        }
    }

    /// Mark or unmark `id` as a favourite and save the catalogue.
    fn toggle_favourite(&mut self, id: u32) {
        let result = load_catalog(&self.path).and_then(|mut catalog| {
            let pump = catalog
                .pumps
                .iter_mut()
                .find(|pump| pump.id == id)
                .ok_or_else(|| tf("pcat.pump_is_gone", &[("value", &id)]))?;
            pump.favourite = !pump.favourite;
            save_catalog(&self.path, &catalog)?;
            Ok(catalog)
        });
        match result {
            Ok(catalog) => self.catalog = catalog,
            Err(error) => self.set_error(error),
        }
    }

    /// Take the browse page's filter from `values`.
    fn read_filter(&mut self, values: &HashMap<String, DialogValue>) {
        if let Some(DialogValue::Bool(only)) = values.get("favourites") {
            self.favourites_only = *only;
        }
        if let Some(index) = choice_value(values, "manufacturer") {
            self.manufacturer = index;
        }
        if let Some(text) = text_value(values, "search") {
            self.search = text.trim().to_string();
        }
    }

    /// A button, choice or table event in the open dialog. Returns whether the dialog must be
    /// rebuilt.
    pub fn handle_event(&mut self, event: &DialogEvent) -> bool {
        let values = &event.current_values;
        let id = event.control_id.as_str();
        match &mut self.page {
            Page::Browse => {
                // The search text and the pump choice travel with every event; read the pump
                // before the filter changes what its index means.
                let pump_index = choice_value(values, "pump");
                let before: Vec<u32> = self.filtered().iter().map(|pump| pump.id).collect();
                if let Some(id) = pump_index.and_then(|index| before.get(index)) {
                    self.selected = Some(*id);
                }
                self.read_filter(values);
                self.status = None;
                let selected = self.shown_selection().map(|pump| pump.id);
                match id {
                    "manufacturer" | "find" | "pump" | "favourites" => {}
                    "duty_search" => {
                        let flow = number_value(values, "duty_q")
                            .map(|q| self.units.from_display(Quantity::Flow, q))
                            .unwrap_or(0.0);
                        let head = number_value(values, "duty_h")
                            .map(|h| self.units.from_display(Quantity::Pressure, h))
                            .unwrap_or(0.0);
                        self.duty = (flow > 0.0 && head >= 0.0).then_some((flow, head));
                        if self.duty.is_none() {
                            self.set_error(t("pcat.duty_needs_q"));
                        }
                    }
                    "duty_clear" => self.duty = None,
                    "favourite" => {
                        let Some(pump) = selected else { return true };
                        self.toggle_favourite(pump);
                    }
                    "new" => self.page = self.new_page(),
                    "copy" | "edit" => {
                        let Some(pump) = selected else { return true };
                        self.page = self.edit_page(pump, id == "copy");
                    }
                    "delete" => {
                        let Some(pump) = selected else { return true };
                        self.page = Page::Delete(pump);
                    }
                    "import" => self.page = Page::Import,
                    "export" => self.page = Page::Export,
                    _ => return false,
                }
                if let Some(pump) = selected {
                    self.selected = Some(pump);
                }
                true
            }
            Page::Edit(form) => {
                let old_unit = form.head_unit;
                form.read(values);
                match id {
                    "head_unit" => {
                        let new_unit =
                            HeadUnit::from_choice(choice_value(values, "head_unit").unwrap_or(0));
                        if new_unit != old_unit {
                            // Convert the typed rows so the curve stays the same.
                            let curve = parse_rows(self.units, old_unit, &form.rows);
                            if curve.len() == form.rows.len() {
                                form.rows = rows_in(self.units, new_unit, &curve);
                            }
                            form.head_unit = new_unit;
                        }
                        true
                    }
                    "redraw" | "points" => true,
                    _ => false,
                }
            }
            Page::Delete(_) | Page::Import | Page::Export => false,
        }
    }

    /// OK or Cancel of the open dialog. Returns whether the catalogue closes.
    pub fn handle_response(&mut self, response: DialogResponse) -> bool {
        let page = self.page.clone();
        match (page, response) {
            (Page::Browse, _) => true,
            (_, DialogResponse::Cancelled) => {
                self.status = None;
                self.browse();
                false
            }
            (Page::Edit(mut form), DialogResponse::Submitted(values)) => {
                form.read(&values);
                if !self.save(&form) {
                    self.page = Page::Edit(form);
                }
                false
            }
            (Page::Delete(id), DialogResponse::Submitted(_)) => {
                self.delete(id);
                false
            }
            (Page::Import, DialogResponse::Submitted(values)) => {
                self.import(&values);
                false
            }
            (Page::Export, DialogResponse::Submitted(values)) => {
                self.export(&values);
                false
            }
        }
    }
}

impl InteractiveCommand for CatalogCommand {
    fn prompt(&self) -> String {
        t("pcat.prompt").to_string()
    }

    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }

    fn on_enter(&mut self) -> CommandStep {
        // The dialog closes the command; an Enter from the command line (OCS presses one after
        // a line with arguments) must not end it.
        CommandStep::NeedPoint
    }

    fn modal_dialog(&self) -> Option<DialogDef> {
        Some(self.dialog())
    }

    fn on_dialog_action(&mut self, event: DialogEvent) -> DialogActionResponse {
        if self.handle_event(&event) {
            DialogActionResponse::ReplaceDialog(Box::new(self.dialog()))
        } else {
            DialogActionResponse::None
        }
    }

    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        if self.handle_response(response) {
            CommandStep::Done
        } else {
            // The dialog reopens on the page the response led to.
            CommandStep::NeedPoint
        }
    }
}

/// The dialog values of `form`, as the edit page would submit them.
fn form_values(form: &Form) -> HashMap<String, DialogValue> {
    let mut values = HashMap::new();
    values.insert("name".to_string(), DialogValue::Text(form.name.clone()));
    values.insert(
        "manufacturer".to_string(),
        DialogValue::Text(form.manufacturer.clone()),
    );
    values.insert("notes".to_string(), DialogValue::Text(form.notes.clone()));
    values.insert("speed".to_string(), DialogValue::Number(form.speed));
    values.insert("rated".to_string(), DialogValue::Number(form.rated));
    values.insert(
        "head_unit".to_string(),
        DialogValue::Choice {
            index: form.head_unit.choice_index(),
            text: String::new(),
        },
    );
    values.insert("points".to_string(), DialogValue::Table(form.rows.clone()));
    values
}

fn button(id: &str, label: &str) -> DialogControl {
    DialogControl::Button {
        id: id.to_string(),
        label: label.to_string(),
        action: None,
        align_h: None,
        width: None,
    }
}

fn manufacturer_of(pump: &PumpEntry) -> String {
    pump.manufacturer
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .unwrap_or(t("pcat.no_manufacturer"))
        .to_string()
}

fn display_name(pump: &PumpEntry) -> String {
    if pump.notes.trim().is_empty() {
        t("pcat.unnamed").to_string()
    } else {
        pump.notes.trim().to_string()
    }
}

fn pump_label(pump: &PumpEntry) -> String {
    let star = if pump.favourite { "★ " } else { "" };
    match pump.manufacturer.as_deref().map(str::trim) {
        Some(manufacturer) if !manufacturer.is_empty() => {
            format!(
                "{star}{} — {} ({manufacturer})",
                pump.id,
                display_name(pump)
            )
        }
        _ => format!("{star}{} — {}", pump.id, display_name(pump)),
    }
}

/// `ID · manufacturer · approval · speed · n points` of the details block.
fn details_line(units: Units, pump: &PumpEntry) -> String {
    let mut parts = vec![format!("ID {}", pump.id), manufacturer_of(pump)];
    if !pump.approval.trim().is_empty() {
        parts.push(pump.approval.trim().to_string());
    }
    if let Some(speed) = pump.speed_rpm {
        parts.push(format!("{speed:.0} {}", speed_unit(units)));
    }
    parts.push(tf("pcat.points_count", &[("count", &pump.curve.len())]));
    parts.join(" · ")
}

fn citation(source: &PumpSource) -> String {
    let mut text = source.citation();
    if let Some(page) = source
        .page
        .as_deref()
        .filter(|page| !page.trim().is_empty())
    {
        text.push_str(&format!(" (p. {page})"));
    }
    text
}

fn curve_of(pump: &PumpEntry) -> Vec<(f64, f64)> {
    pump.curve
        .iter()
        .map(|point| (point.flow.l_min(), point.pressure.bar()))
        .collect()
}

/// Unit symbol of the pump speed: 1/min in metric, rpm in US customary.
fn speed_unit(units: Units) -> &'static str {
    match units {
        Units::Metric => "1/min",
        Units::Us => "rpm",
    }
}

fn import_dialog() -> DialogDef {
    DialogDef::new(t("pcat.import_pump_catalog"))
        .width(660.0)
        .submit_label(t("pcat.import_button"))
        .cancel_label(t("pcat.back"))
        .with_control(DialogControl::FilePicker {
            id: "file".to_string(),
            label: t("pcat.catalog_file_dat_or_json").to_string(),
            default_path: String::new(),
            filter_name: t("pcat.pump_catalog").to_string(),
            extensions: vec!["dat".to_string(), "json".to_string()],
            save: false,
        })
        .with_control(DialogControl::Choice {
            id: "policy".to_string(),
            label: t("pcat.on_duplicate_ids").to_string(),
            options: vec![
                t("pcat.skip_existing").to_string(),
                t("pcat.replace_existing").to_string(),
                t("pcat.keep_both_new_id").to_string(),
            ],
            default_index: 0,
        })
        .with_control(DialogControl::InfoText {
            text: t("pcat.the_file_is_merged_into").to_string(),
            align_h: None,
        })
}

fn export_dialog(path: &Path) -> DialogDef {
    DialogDef::new(t("pcat.export_pump_catalog"))
        .width(660.0)
        .submit_label(t("pcat.export_button"))
        .cancel_label(t("pcat.back"))
        .with_control(DialogControl::Choice {
            id: "format".to_string(),
            label: t("pcat.format").to_string(),
            options: vec![
                t("pcat.native_json_json").to_string(),
                t("pcat.legacy_pump_file_dat").to_string(),
            ],
            default_index: 0,
        })
        .with_control(DialogControl::FilePicker {
            id: "file".to_string(),
            label: t("pcat.target_file").to_string(),
            default_path: path.with_extension("export.json").display().to_string(),
            filter_name: t("pcat.pump_catalog").to_string(),
            extensions: vec!["json".to_string(), "dat".to_string()],
            save: true,
        })
        .with_control(DialogControl::InfoText {
            text: t("pcat.json_is_lossless_pump_file_dat").to_string(),
            align_h: None,
        })
}

// ---------------------------------------------------------------------------
// Dialog value parsing
// ---------------------------------------------------------------------------

fn text_value<'a>(values: &'a HashMap<String, DialogValue>, id: &str) -> Option<&'a str> {
    match values.get(id) {
        Some(DialogValue::Text(text)) => Some(text.as_str()),
        _ => None,
    }
}

fn number_value(values: &HashMap<String, DialogValue>, id: &str) -> Option<f64> {
    match values.get(id) {
        Some(DialogValue::Number(value)) => Some(*value),
        _ => None,
    }
}

fn choice_value(values: &HashMap<String, DialogValue>, id: &str) -> Option<usize> {
    match values.get(id) {
        Some(DialogValue::Choice { index, .. }) => Some(*index),
        _ => None,
    }
}

fn file_value(values: &HashMap<String, DialogValue>, id: &str) -> Option<String> {
    match values.get(id) {
        Some(DialogValue::FilePath(path)) => Some(path.clone()),
        _ => None,
    }
}

/// Apply a submitted add/edit dialog on top of `fallback`.
///
/// Curve values are entered in the chosen [`HeadUnit`]; the returned draft
/// stores bar. Rejects fewer/more than [`MIN_CURVE_POINTS`]/
/// [`MAX_CURVE_POINTS`] points, non-finite or negative values, and flows that
/// are not strictly increasing (the same checks the library applies).
pub fn draft_from_values(
    values: &HashMap<String, DialogValue>,
    fallback: &PumpDraft,
) -> Result<PumpDraft, String> {
    draft_from_values_in(crate::units::current(), values, fallback)
}

/// [`draft_from_values`] for a dialog shown in display `units`: flows are
/// typed in l/min or gpm, heads in the chosen [`HeadUnit`] of those units.
pub fn draft_from_values_in(
    units: Units,
    values: &HashMap<String, DialogValue>,
    fallback: &PumpDraft,
) -> Result<PumpDraft, String> {
    let name = text_value(values, "name")
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .ok_or_else(|| t("pcat.the_pump_name_must_not").to_string())?
        .to_string();
    let head_unit = HeadUnit::from_choice(choice_value(values, "head_unit").unwrap_or(0));
    let speed = number_value(values, "speed").unwrap_or(0.0);
    if !speed.is_finite() {
        return Err(t("pcat.the_speed_is_not_a").to_string());
    }
    let rows = match values.get("points") {
        Some(DialogValue::Table(rows)) => rows,
        _ => return Err(t("pcat.the_curve_table_is_missing").to_string()),
    };
    let mut curve = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        if row.iter().all(|cell| cell.trim().is_empty()) {
            continue;
        }
        if row.len() < 2 {
            return Err(tf("pcat.curve_row_needs_q_and", &[("value", &(index + 1))]));
        }
        let flow = parse_number(&row[0], "Q")?;
        let head = parse_number(&row[1], "H")?;
        if flow < 0.0 || head < 0.0 {
            return Err(tf(
                "pcat.curve_row_has_a_negative",
                &[("value", &(index + 1))],
            ));
        }
        curve.push((
            units.from_display(Quantity::Flow, flow),
            head_unit.to_bar(units, head),
        ));
    }
    if !(MIN_CURVE_POINTS..=MAX_CURVE_POINTS).contains(&curve.len()) {
        return Err(tf(
            "pcat.a_pump_needs_curve_points",
            &[
                ("MIN_CURVE_POINTS", &MIN_CURVE_POINTS),
                ("MAX_CURVE_POINTS", &MAX_CURVE_POINTS),
                ("count", &curve.len()),
            ],
        ));
    }
    for pair in curve.windows(2) {
        if pair[1].0 <= pair[0].0 {
            return Err(tf(
                "pcat.curve_flows_must_be_strictly",
                &[
                    ("value", &units.format(Quantity::Flow, pair[0].0, 2)),
                    ("value2", &units.format(Quantity::Flow, pair[1].0, 2)),
                ],
            ));
        }
    }
    Ok(PumpDraft {
        id: fallback.id,
        name,
        manufacturer: text_value(values, "manufacturer")
            .map(str::trim)
            .unwrap_or("")
            .to_string(),
        notes: text_value(values, "notes")
            .map(str::trim)
            .unwrap_or("")
            .to_string(),
        speed_rpm: (speed > 0.0).then_some(speed),
        head_unit,
        curve_lpm_bar: curve,
        rated_flow_lpm: number_value(values, "rated")
            .filter(|rated| rated.is_finite() && *rated > 0.0)
            .map(|rated| units.from_display(Quantity::Flow, rated))
            .or(fallback
                .rated_flow_lpm
                .filter(|_| !values.contains_key("rated"))),
    })
}

fn parse_number(text: &str, what: &str) -> Result<f64, String> {
    let value = crate::units::parse_number(text).ok_or_else(|| {
        tf(
            "pcat.is_not_a_number",
            &[("what", &what), ("text", &format!("{:?}", text))],
        )
    })?;
    if !value.is_finite() {
        return Err(tf(
            "pcat.is_not_finite",
            &[("what", &what), ("text", &format!("{:?}", text))],
        ));
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: u32, name: &str, points: &[(f64, f64)]) -> PumpEntry {
        PumpEntry::new(
            id,
            name,
            points
                .iter()
                .map(|(flow, pressure)| PumpCurvePoint {
                    flow: Flow::from_l_min(*flow),
                    pressure: Pressure::from_bar(*pressure),
                })
                .collect(),
        )
    }

    #[test]
    fn draft_dialog_round_trips_points_and_converts_metres() {
        let draft = PumpDraft {
            id: None,
            name: "Test".to_string(),
            manufacturer: "ACME".to_string(),
            notes: String::new(),
            speed_rpm: Some(1450.0),
            head_unit: HeadUnit::Metre,
            curve_lpm_bar: vec![(0.0, 4.0), (500.0, 3.5), (1000.0, 3.0)],
            rated_flow_lpm: None,
        };
        let mut values = HashMap::new();
        values.insert("name".to_string(), DialogValue::Text("Test".to_string()));
        values.insert(
            "manufacturer".to_string(),
            DialogValue::Text("ACME".to_string()),
        );
        values.insert("speed".to_string(), DialogValue::Number(1450.0));
        values.insert(
            "head_unit".to_string(),
            DialogValue::Choice {
                index: 1,
                text: "m water column (m WS)".to_string(),
            },
        );
        values.insert(
            "points".to_string(),
            DialogValue::Table(vec![
                vec!["0".to_string(), "40.774".to_string()],
                vec!["500".to_string(), "35.678".to_string()],
                vec!["1000".to_string(), "30.581".to_string()],
            ]),
        );
        let parsed = draft_from_values(&values, &draft).expect("valid dialog");
        assert_eq!(parsed.curve_lpm_bar.len(), 3);
        assert!((parsed.curve_lpm_bar[1].1 - 3.5).abs() < 1e-3);
        assert_eq!(parsed.head_unit, HeadUnit::Metre);
        assert_eq!(parsed.speed_rpm, Some(1450.0));
    }

    #[test]
    fn draft_validation_rejects_point_count_and_descending_flow() {
        let fallback = new_draft();
        let mut values = HashMap::new();
        values.insert("name".to_string(), DialogValue::Text("Test".to_string()));
        values.insert(
            "points".to_string(),
            DialogValue::Table(vec![
                vec!["0".to_string(), "4".to_string()],
                vec!["500".to_string(), "3".to_string()],
            ]),
        );
        assert!(draft_from_values(&values, &fallback).is_err());

        values.insert(
            "points".to_string(),
            DialogValue::Table(
                (0..=MAX_CURVE_POINTS)
                    .map(|index| vec![(index * 100).to_string(), "3".to_string()])
                    .collect(),
            ),
        );
        assert!(draft_from_values(&values, &fallback).is_err());

        values.insert(
            "points".to_string(),
            DialogValue::Table(vec![
                vec!["0".to_string(), "4".to_string()],
                vec!["500".to_string(), "3".to_string()],
                vec!["400".to_string(), "2".to_string()],
            ]),
        );
        let error = draft_from_values(&values, &fallback).expect_err("descending flow");
        assert!(error.contains("increasing"), "{error}");
    }

    fn temp_path(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("spri-pcat-unit-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir.join("pumps.json")
    }

    fn sample_catalog() -> PumpCatalog {
        let mut catalog = PumpCatalog::new();
        for (id, name, maker, head) in [
            (1, "Etanorm 50-200", "KSB", 8.0),
            (2, "Etanorm 65-250", "KSB", 9.0),
            (3, "NB 80-200", "Grundfos", 7.0),
        ] {
            let mut pump = entry(
                id,
                name,
                &[(0.0, head), (1000.0, head - 1.0), (2000.0, head - 3.0)],
            );
            pump.manufacturer = Some(maker.to_string());
            catalog.add(pump).expect("valid pump");
        }
        catalog
    }

    fn command(tag: &str, units: Units) -> CatalogCommand {
        let path = temp_path(tag);
        let catalog = sample_catalog();
        save_catalog(&path, &catalog).expect("save");
        CatalogCommand::new(path, catalog, units)
    }

    fn controls(dialog: &DialogDef) -> Vec<DialogControl> {
        fn walk(control: &DialogControl, out: &mut Vec<DialogControl>) {
            match control {
                DialogControl::Row { controls, .. }
                | DialogControl::Column { controls, .. }
                | DialogControl::Fields { controls, .. } => {
                    controls.iter().for_each(|child| walk(child, out))
                }
                other => out.push(other.clone()),
            }
        }
        let mut out = Vec::new();
        for row in &dialog.rows {
            row.controls
                .iter()
                .for_each(|control| walk(control, &mut out));
        }
        out
    }

    fn choice_options(dialog: &DialogDef, wanted: &str) -> Option<(Vec<String>, usize)> {
        controls(dialog)
            .into_iter()
            .find_map(|control| match control {
                DialogControl::Choice {
                    id,
                    options,
                    default_index,
                    ..
                } if id == wanted => Some((options, default_index)),
                _ => None,
            })
    }

    fn table_rows(dialog: &DialogDef) -> Vec<Vec<String>> {
        controls(dialog)
            .into_iter()
            .find_map(|control| match control {
                DialogControl::Table { id, rows, .. } if id == "points" => Some(rows),
                _ => None,
            })
            .expect("points table")
    }

    fn event(id: &str, values: HashMap<String, DialogValue>) -> DialogEvent {
        DialogEvent {
            control_id: id.to_string(),
            action: "click".to_string(),
            value: None,
            current_values: values,
        }
    }

    fn choice(index: usize) -> DialogValue {
        DialogValue::Choice {
            index,
            text: String::new(),
        }
    }

    #[test]
    fn browse_shows_the_selected_pump_with_its_curve_and_filters_live() {
        let mut command = command("browse", Units::Metric);
        let dialog = command.dialog();
        let (pumps, selected) = choice_options(&dialog, "pump").expect("pump choice");
        assert_eq!(pumps.len(), 3);
        assert_eq!(selected, 0);
        assert!(pumps[2].contains("NB 80-200") && pumps[2].contains("Grundfos"));
        assert!(controls(&dialog)
            .iter()
            .any(|control| matches!(control, DialogControl::Svg { id, .. } if id == "curve")));
        let (makers, _) = choice_options(&dialog, "manufacturer").expect("maker filter");
        assert_eq!(makers, ["All manufacturers (3)", "Grundfos (1)", "KSB (2)"]);

        // Picking Grundfos narrows the list at once.
        let mut values = HashMap::new();
        values.insert("manufacturer".to_string(), choice(1));
        values.insert("pump".to_string(), choice(0));
        assert!(command.handle_event(&event("manufacturer", values)));
        let (pumps, _) = choice_options(&command.dialog(), "pump").expect("pump choice");
        assert_eq!(pumps.len(), 1);

        // A search over all manufacturers.
        let mut values = HashMap::new();
        values.insert("manufacturer".to_string(), choice(0));
        values.insert(
            "search".to_string(),
            DialogValue::Text("65-250".to_string()),
        );
        values.insert("pump".to_string(), choice(0));
        assert!(command.handle_event(&event("find", values)));
        let dialog = command.dialog();
        let (pumps, _) = choice_options(&dialog, "pump").expect("pump choice");
        assert_eq!(pumps.len(), 1);
        assert!(pumps[0].contains("65-250"));
        // The details follow the shown pump.
        assert!(controls(&dialog).iter().any(|control| matches!(
            control,
            DialogControl::StyledText { text, .. } if text == "Etanorm 65-250"
        )));
    }

    #[test]
    fn edit_saves_to_the_file_and_returns_to_the_list() {
        let mut command = command("edit", Units::Metric);
        let mut values = HashMap::new();
        values.insert("pump".to_string(), choice(1));
        assert!(command.handle_event(&event("edit", values)));
        let dialog = command.dialog();
        assert_eq!(dialog.submit_label, "Save");
        assert_eq!(table_rows(&dialog)[1], ["1000", "8"]);

        let mut values = form_values(match &command.page {
            Page::Edit(form) => form,
            other => panic!("edit page expected, got {other:?}"),
        });
        values.insert(
            "name".to_string(),
            DialogValue::Text("Etanorm 65-250 new".into()),
        );
        assert!(!command.handle_response(DialogResponse::Submitted(values)));
        assert_eq!(command.page, Page::Browse);
        let status = command.status.clone().expect("status");
        assert!(!status.error, "{}", status.text);
        let stored = load_catalog(&command.path).expect("reload");
        assert_eq!(stored.get(2).expect("pump 2").notes, "Etanorm 65-250 new");
        assert_eq!(stored.pumps.len(), 3);
    }

    #[test]
    fn a_failed_save_keeps_the_typed_values_and_says_why() {
        let mut command = command("bad", Units::Metric);
        assert!(command.handle_event(&event("new", HashMap::new())));
        let mut values = HashMap::new();
        values.insert("name".to_string(), DialogValue::Text("Mine".into()));
        values.insert(
            "points".to_string(),
            DialogValue::Table(vec![
                vec!["0".into(), "5".into()],
                vec!["500".into(), "4".into()],
                vec!["400".into(), "3".into()],
            ]),
        );
        assert!(!command.handle_response(DialogResponse::Submitted(values)));
        let dialog = command.dialog();
        assert_eq!(dialog.submit_label, "Save", "still on the edit page");
        assert_eq!(table_rows(&dialog)[2], ["400", "3"]);
        assert!(command
            .status
            .as_ref()
            .is_some_and(|status| status.error && status.text.contains("increasing")));
        // Back returns to the list without saving.
        assert!(!command.handle_response(DialogResponse::Cancelled));
        assert_eq!(command.page, Page::Browse);
        assert_eq!(load_catalog(&command.path).expect("reload").pumps.len(), 3);
    }

    #[test]
    fn changing_the_head_unit_converts_the_typed_points() {
        let mut command = command("unit", Units::Metric);
        assert!(command.handle_event(&event("new", HashMap::new())));
        let mut values = HashMap::new();
        values.insert("head_unit".to_string(), choice(1));
        values.insert(
            "points".to_string(),
            DialogValue::Table(vec![
                vec!["0".into(), "4".into()],
                vec!["500".into(), "3.5".into()],
                vec!["1000".into(), "3".into()],
            ]),
        );
        assert!(command.handle_event(&event("head_unit", values)));
        let rows = table_rows(&command.dialog());
        let metres: f64 = rows[0][1].parse().expect("number");
        assert!((metres * HEAD_BAR_PER_M - 4.0).abs() < 1e-3, "{rows:?}");
    }

    #[test]
    fn the_edit_page_shows_and_parses_us_units() {
        let mut command = command("us", Units::Us);
        assert!(command.handle_event(&event("edit", HashMap::new())));
        let dialog = command.dialog();
        let headers = controls(&dialog)
            .into_iter()
            .find_map(|control| match control {
                DialogControl::Table { headers, .. } => Some(headers),
                _ => None,
            })
            .expect("table");
        assert_eq!(headers, ["Q (gpm)", "H (psi)"]);
        let rows = table_rows(&dialog);
        assert_eq!(rows[0][1], "116.03", "8 bar = 116.03 psi");
        let form = match &command.page {
            Page::Edit(form) => form.clone(),
            other => panic!("{other:?}"),
        };
        let draft =
            draft_from_values_in(Units::Us, &form_values(&form), &new_draft()).expect("valid");
        assert!((draft.curve_lpm_bar[1].0 - 1000.0).abs() < 0.1);
        assert!((draft.curve_lpm_bar[0].1 - 8.0).abs() < 1e-3);
    }

    #[test]
    fn delete_asks_first_and_back_keeps_the_pump() {
        let mut command = command("delete", Units::Metric);
        assert!(command.handle_event(&event("delete", HashMap::new())));
        let dialog = command.dialog();
        assert_eq!(dialog.submit_label, "Delete");
        assert!(!command.handle_response(DialogResponse::Cancelled));
        assert_eq!(load_catalog(&command.path).expect("reload").pumps.len(), 3);

        assert!(command.handle_event(&event("delete", HashMap::new())));
        assert!(!command.handle_response(DialogResponse::Submitted(HashMap::new())));
        assert_eq!(command.page, Page::Browse);
        let stored = load_catalog(&command.path).expect("reload");
        assert_eq!(stored.pumps.len(), 2);
        assert!(stored.get(1).is_none());
        // Closing the list ends the command.
        assert!(command.handle_response(DialogResponse::Cancelled));
    }

    #[test]
    fn copy_makes_a_new_pump_and_keeps_the_original() {
        let mut command = command("copy", Units::Metric);
        assert!(command.handle_event(&event("copy", HashMap::new())));
        let form = match &command.page {
            Page::Edit(form) => form.clone(),
            other => panic!("{other:?}"),
        };
        assert_eq!(form.id, None);
        assert!(!command.handle_response(DialogResponse::Submitted(form_values(&form))));
        let stored = load_catalog(&command.path).expect("reload");
        assert_eq!(stored.pumps.len(), 4);
        assert_eq!(stored.get(4).expect("copy").notes, "Etanorm 50-200 (copy)");
        assert_eq!(command.selected, Some(4));
    }

    #[test]
    fn the_edit_page_shows_the_published_source_read_only() {
        let mut command = command("source", Units::Metric);
        let mut catalog = command.catalog.clone();
        let mut pump = catalog.get(1).cloned().expect("pump");
        pump.source = Some(PumpSource {
            url: "https://example.invalid/pump.pdf".to_string(),
            retrieved: "2026-11-12".to_string(),
            document: "Manufacturer data book".to_string(),
            revision: "2024".to_string(),
            method: "table".to_string(),
            page: Some("12".to_string()),
            table: None,
            notes: None,
        });
        catalog.replace(pump).expect("replace");
        command.catalog = catalog;
        assert!(command.handle_event(&event("edit", HashMap::new())));
        let info: Vec<String> = controls(&command.dialog())
            .into_iter()
            .filter_map(|control| match control {
                DialogControl::InfoText { text, .. } => Some(text),
                _ => None,
            })
            .collect();
        assert!(info
            .iter()
            .any(|text| text.contains("example.invalid") && text.contains("p. 12")));
    }

    #[test]
    fn favourites_filter_and_the_rated_flow_round_trips() {
        let mut command = command("fav", Units::Metric);
        // Mark pump 2 as a favourite.
        let mut values = HashMap::new();
        values.insert("pump".to_string(), choice(1));
        assert!(command.handle_event(&event("favourite", values)));
        assert!(
            load_catalog(&command.path)
                .expect("stored")
                .get(2)
                .expect("2")
                .favourite
        );
        let mut values = HashMap::new();
        values.insert("favourites".to_string(), DialogValue::Bool(true));
        assert!(command.handle_event(&event("favourites", values)));
        let (pumps, _) = choice_options(&command.dialog(), "pump").expect("pumps");
        assert_eq!(pumps.len(), 1);
        assert!(pumps[0].starts_with("★ 2"), "{pumps:?}");

        // Rated flow set on the edit page shows as the red line and is stored.
        assert!(command.handle_event(&event("edit", HashMap::new())));
        let Page::Edit(form) = command.page.clone() else {
            panic!("edit page");
        };
        let mut values = form_values(&form);
        values.insert("rated".to_string(), DialogValue::Number(1200.0));
        assert!(!command.handle_response(DialogResponse::Submitted(values)));
        let stored = load_catalog(&command.path).expect("stored");
        assert!((stored.get(2).expect("2").duty_point.flow.l_min() - 1200.0).abs() < 1e-6);
        assert!(format!("{:?}", command.dialog()).contains("rated flow"));
    }

    #[test]
    fn duty_point_search_keeps_the_pumps_that_reach_it() {
        let mut command = command("duty", Units::Metric);
        // Heads at 1000 l/min: pump 1 = 7, pump 2 = 8, pump 3 = 6 bar.
        let mut values = HashMap::new();
        values.insert("duty_q".to_string(), DialogValue::Number(1000.0));
        values.insert("duty_h".to_string(), DialogValue::Number(6.5));
        assert!(command.handle_event(&event("duty_search", values)));
        let (pumps, _) = choice_options(&command.dialog(), "pump").expect("pumps");
        assert_eq!(pumps.len(), 2, "{pumps:?}");
        assert!(
            pumps[0].starts_with("1 —") && pumps[0].contains("Δ +0.50"),
            "{pumps:?}"
        );
        assert!(command.handle_event(&event("duty_clear", HashMap::new())));
        let (pumps, _) = choice_options(&command.dialog(), "pump").expect("pumps");
        assert_eq!(pumps.len(), 3);
    }
}
