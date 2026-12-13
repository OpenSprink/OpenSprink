//! Command entry points for the drawing setup and the project dialog.
//!
//! The drawing's project record (NOD) is the truth for the project header and
//! the plugin settings. The process-wide session state reflects the active
//! drawing: [`sync_session_from_drawing`] runs before every plugin command
//! (`lib.rs`), and `SPRI_PROJECT` writes accepted values back into the record.

use crate::i18n::{t, tf};
use crate::units::Quantity;
use std::sync::Mutex;

use std::collections::HashMap;

use ocs_plugin_api::dialog::{
    DialogActionResponse, DialogControl, DialogDef, DialogEvent, DialogResponse, DialogRow,
    DialogValue, TextStyle,
};
use ocs_plugin_api::host::{CommandStep, HostApi, InteractiveCommand};
use spri_model::ProjectHeader;

use super::bootstrap::BootstrapReport;
use super::dialog::{
    cover_dialog, design_basis_dialog, dry_dialog, is_storage_hazard, parse_cover_submitted,
    parse_dry_submitted, parse_extras_submitted, parse_header_submitted, parse_storage_submitted,
    parse_submitted, project_dialog, project_extras_dialog, storage_dialog, PluginSettings,
    SystemType, ValidationError,
};

/// In-process project state between dialogs.
#[derive(Debug, Clone)]
struct SessionState {
    header: ProjectHeader,
    settings: PluginSettings,
}

impl Default for SessionState {
    fn default() -> Self {
        Self {
            header: ProjectHeader::with_water_defaults(),
            settings: PluginSettings::default(),
        }
    }
}

thread_local! {
    /// The session state. Thread-local: the plugin runs on one thread (the plugin runner's
    /// loop), and parallel tests, each with its own drawing, must not see another test's
    /// project header (a shared copy let one test calculate with another's design area).
    static STATE: std::cell::RefCell<SessionState> = std::cell::RefCell::new(SessionState::default());
}

/// A consistent copy of the current session state.
pub fn current_state() -> (ProjectHeader, PluginSettings) {
    STATE.with(|state| {
        let state = state.borrow();
        (state.header.clone(), state.settings.clone())
    })
}

/// Replace the session state (used by the dialog command and by tests).
pub fn set_current_state(header: ProjectHeader, settings: PluginSettings) {
    STATE.with(|state| {
        let mut state = state.borrow_mut();
        state.header = header;
        state.settings = settings;
    });
}

/// Key of the plugin settings inside [`spri_model::Project::legacy`].
pub const SETTINGS_KEY: &str = "ocs.plugin_settings";

/// Read the plugin settings stored in a project record.
///
/// This is the one source for every calculation/report decision that depends
/// on the project settings (calculation mode, standard, system type, units):
/// `project.legacy[SETTINGS_KEY]` when present, otherwise
/// [`PluginSettings::default`]. A record without the key never borrows another
/// drawing's session: the process-wide session state is only the current
/// dialog run (`SPRI_PROJECT` steps). The next save writes the defaults into
/// the record (`persist_to_drawing`).
pub(crate) fn settings_of(project: &spri_model::Project) -> PluginSettings {
    project
        .legacy
        .get(SETTINGS_KEY)
        .and_then(|value| serde_json::from_value::<PluginSettings>(value.clone()).ok())
        .unwrap_or_default()
}

/// Load the active drawing's header and settings into the session state.
///
/// Every drawing starts from the defaults when it has no project record, and
/// an existing record without `ocs.plugin_settings` resets the session to the
/// defaults too. The process-wide session never carries another drawing's
/// values into this one; it is only the current dialog run (`SPRI_PROJECT`
/// keeps its steps in the separate pending state). An unreadable record is
/// reported and the session is left unchanged.
pub fn sync_session_from_drawing(host: &mut dyn HostApi) {
    let project = match crate::persist::load_project(host) {
        Ok(Some(project)) => project,
        Ok(None) => {
            let defaults = SessionState::default();
            set_current_state(defaults.header, defaults.settings);
            crate::features::floors::set_current("");
            return;
        }
        Err(error) => {
            host.push_error(&tf("setup.cannot_read_record", &[("error", &error)]));
            return;
        }
    };
    crate::features::floors::set_current(&project.current_floor);
    let settings = project
        .legacy
        .get(SETTINGS_KEY)
        .and_then(|value| serde_json::from_value::<PluginSettings>(value.clone()).ok())
        .unwrap_or_default();
    set_current_state(project.header, settings);
}

/// Write `header` and `settings` into the drawing's project record, creating
/// the record when the drawing has none (network and results are kept).
pub fn persist_to_drawing(
    host: &mut dyn HostApi,
    header: &ProjectHeader,
    settings: &PluginSettings,
) -> Result<(), String> {
    let mut project = crate::persist::load_project(host)
        .map_err(|error| error.to_string())?
        .unwrap_or_else(spri_model::Project::new);
    // The standard-basis snapshot holds the rule values of the standard,
    // hazard class and design inputs it was captured with; a change of any of
    // them makes it stale. Dropped here, the next gather captures it again
    // (a changed design input must not leave the old density behind). An
    // imported project's basis survives as long as nothing changes.
    let old = &project.header;
    let old_standard = settings_of(&project).standard.label();
    let basis_inputs_changed = old.standard != header.standard
        || old.hazard_class != header.hazard_class
        || (old.design_density_mm_min - header.design_density_mm_min).abs() > 1e-9
        || (old.design_area_m2 - header.design_area_m2).abs() > 1e-9
        || (old.design_duration_min - header.design_duration_min).abs() > 1e-9
        || (old.hose_allowance_l_min - header.hose_allowance_l_min).abs() > 1e-9
        || old_standard != settings.standard.label();
    if basis_inputs_changed {
        project.tables.standard_basis = None;
    }
    project.header = header.clone();
    // The table chosen in this dialog run takes effect on OK.
    if let Some(name) =
        crate::features::aequival_manager::adopt_pending_project_table(&mut project)?
    {
        host.push_info(&tf("aeq.used_in_project_record", &[("name", &name)]));
    }
    // Typed header fields are the only source now; drop cover keys migrated
    // from older records on the next save.
    project.remove_legacy_cover_keys();
    let value = serde_json::to_value(settings).map_err(|error| error.to_string())?;
    project.legacy.insert(SETTINGS_KEY.to_string(), value);
    crate::persist::save_project(host, &project).map_err(|error| error.to_string())
}

/// `SPRI_SETUP`: create the Sprinkler layer scheme, text style and symbols.
///
/// Also rebuilds the existing `SPRI_SYM_*` block definitions in place, so a
/// drawing made with an older plugin gets the current symbols (and 3-D heads).
pub fn run_setup_command(host: &mut dyn HostApi) {
    match super::bootstrap::refresh_symbol_blocks(host) {
        Ok(report) => report_setup(host, &report),
        Err(error) => host.push_error(&tf("setup.error", &[("error", &error)])),
    }
}

fn report_setup(host: &mut dyn HostApi, report: &BootstrapReport) {
    if report.is_noop() {
        host.push_info(&tf(
            "setup.already_set_up",
            &[("count", &report.already_present)],
        ));
        return;
    }
    host.push_info(&tf(
        "setup.created",
        &[
            ("layers", &report.created_layers.len()),
            ("styles", &report.created_text_styles.len()),
            ("blocks", &report.created_blocks.len()),
            ("count", &report.already_present),
        ],
    ));
    if !report.created_layers.is_empty() {
        host.push_info(&tf(
            "setup.layers",
            &[("names", &report.created_layers.join(", "))],
        ));
    }
    if !report.created_blocks.is_empty() {
        host.push_info(&tf(
            "setup.blocks",
            &[("names", &report.created_blocks.join(", "))],
        ));
    }
}

/// `SPRI_PROJECT`: the project data window. One dialog with a page row (Project, Storage when
/// the hazard is a storage hazard, Design area / hydrant / pages, Cover sheet, Design basis);
/// switching pages keeps what was typed, Apply validates and saves everything at once, Cancel
/// discards everything. `SPRI_PROJECT_APPLY` then reports and saves with host access.
pub fn run_project_command(host: &mut dyn HostApi) {
    // A fresh window: drop a table choice left by a cancelled one.
    crate::features::aequival_manager::clear_pending_project_table();
    let areas = crate::persist::load_project(host)
        .ok()
        .flatten()
        .map(|project| {
            project
                .design_areas
                .iter()
                .map(|area| area.number.clone())
                .collect()
        })
        .unwrap_or_default();
    let (header, settings) = current_state();
    crate::interactive::start(host, Box::new(ProjectWindow::new(header, settings, areas)));
}

/// `SPRI_PROJECT_APPLY`: report the stored dialog outcome.
pub fn apply_project_command(host: &mut dyn HostApi) {
    match take_outcome() {
        Some(ProjectOutcome::Applied(header, settings)) => {
            set_current_state((*header).clone(), (*settings).clone());
            crate::features::foam::warn_on_project_change(host, &header, &settings);
            crate::undo::begin(host, t("setup.undo_project"));
            let saved = persist_to_drawing(host, &header, &settings);
            crate::undo::end(host);
            report_project(host, &header, &settings);
            match saved {
                Ok(()) => host.push_info(t("setup.project_saved")),
                Err(error) => {
                    host.push_error(&tf("setup.project_save_failed", &[("error", &error)]))
                }
            }
        }
        Some(ProjectOutcome::Errors(errors)) => {
            for error in errors {
                host.push_error(&tf("setup.project_error", &[("error", &error)]));
            }
        }
        None => host.push_info(t("setup.no_pending_response")),
    }
}

/// One submitted `SPRI_PROJECT` window.
enum ProjectOutcome {
    /// The values validated and were stored in the session state.
    Applied(Box<ProjectHeader>, Box<PluginSettings>),
    /// Validation failed; the state is unchanged.
    #[allow(dead_code)]
    Errors(Vec<ValidationError>),
}

fn outcome_state() -> &'static Mutex<Option<ProjectOutcome>> {
    thread_local! {
        // Per thread: the plugin runs on one thread; parallel tests must not share it.
        static OUTCOME: &'static std::sync::Mutex<Option<ProjectOutcome>> =
            Box::leak(Box::new(std::sync::Mutex::new(None)));
    }
    OUTCOME.with(|cell| *cell)
}

fn store_outcome(outcome: ProjectOutcome) {
    *outcome_state()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(outcome);
}

fn take_outcome() -> Option<ProjectOutcome> {
    outcome_state()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .take()
}

/// A page of the project window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectPage {
    /// Project, standard and system (`project_dialog`).
    General,
    /// Storage data, only for a storage hazard (`storage_dialog`).
    Storage,
    /// Current design area, hydrant allowance, start pages, deluge (`project_extras_dialog`).
    Extras,
    /// Cover sheet data (`cover_dialog`).
    Cover,
    /// Design basis (`design_basis_dialog`).
    Basis,
    /// Dry valve, air pressure and accelerator, only for dry and pre-action
    /// systems (`dry_dialog`).
    Dry,
}

impl ProjectPage {
    const ALL: [ProjectPage; 6] = [
        ProjectPage::General,
        ProjectPage::Storage,
        ProjectPage::Extras,
        ProjectPage::Cover,
        ProjectPage::Basis,
        ProjectPage::Dry,
    ];

    fn id(self) -> &'static str {
        match self {
            Self::General => "page_general",
            Self::Storage => "page_storage",
            Self::Extras => "page_extras",
            Self::Cover => "page_cover",
            Self::Basis => "page_basis",
            Self::Dry => "page_dry",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::General => t("setup.page_general"),
            Self::Storage => t("setup.page_storage"),
            Self::Extras => t("setup.page_extras"),
            Self::Cover => t("setup.page_cover"),
            Self::Basis => t("setup.page_basis"),
            Self::Dry => t("setup.page_dry"),
        }
    }

    fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|page| page.id() == id)
    }
}

/// Id of the error line every page carries (rewritten in place on a failed page switch, so
/// the typed values stay).
const ERRORS_ID: &str = "project_errors";

/// The project data window (`SPRI_PROJECT`).
pub struct ProjectWindow {
    header: ProjectHeader,
    settings: PluginSettings,
    page: ProjectPage,
    /// Numbers of the drawing's design areas, for the current-area choice.
    areas: Vec<String>,
    errors: Vec<String>,
    open: bool,
}

/// Control id of the Project window's button to the ceiling/in-rack protection matrix.
const PROTECTION_ID: &str = "open_protection";

thread_local! {
    /// The Project window closed through its protection button: open the matrix after
    /// `SPRI_PROJECT_APPLY` saved the project.
    static OPEN_PROTECTION: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether the protection matrix should open now (and reset the request).
pub fn take_open_protection() -> bool {
    OPEN_PROTECTION.with(|cell| cell.replace(false))
}

impl ProjectWindow {
    /// The window on the General page for `header`/`settings`; `areas` are the drawing's
    /// design-area numbers.
    pub fn new(header: ProjectHeader, settings: PluginSettings, areas: Vec<String>) -> Self {
        Self {
            header,
            settings,
            page: ProjectPage::General,
            areas,
            errors: Vec::new(),
            open: true,
        }
    }

    /// The pages shown for the current values (Storage only for a storage hazard).
    pub fn pages(&self) -> Vec<ProjectPage> {
        ProjectPage::ALL
            .into_iter()
            .filter(|page| match page {
                ProjectPage::Storage => is_storage_hazard(&self.header.hazard_class),
                ProjectPage::Dry => matches!(
                    self.settings.system,
                    SystemType::Dry | SystemType::PreAction
                ),
                _ => true,
            })
            .collect()
    }

    /// The dialog of the shown page.
    pub fn dialog(&self) -> DialogDef {
        let inner = self.page_dialog(self.page);
        let mut dialog = DialogDef::new(t("setup.project_window"))
            .submit_label(t("setup.apply"))
            .cancel_label(t("common.cancel"));
        dialog.width = inner.width;
        let tabs: Vec<DialogControl> = self
            .pages()
            .into_iter()
            .map(|page| {
                if page == self.page {
                    DialogControl::StyledText {
                        text: format!("▶ {}", page.label()),
                        style: TextStyle::Strong,
                        align_h: None,
                    }
                } else {
                    DialogControl::Button {
                        id: page.id().to_string(),
                        label: page.label().to_string(),
                        action: None,
                        align_h: None,
                        width: None,
                    }
                }
            })
            .collect();
        dialog.rows.push(DialogRow::new(tabs));
        // Ceiling/in-rack protection is project data with its own matrix window.
        dialog.rows.push(DialogRow::single(DialogControl::Button {
            id: PROTECTION_ID.to_string(),
            label: format!("{}…", t("ribbon.protection")),
            action: None,
            align_h: None,
            width: None,
        }));
        dialog.rows.push(DialogRow::single(DialogControl::Label {
            id: ERRORS_ID.to_string(),
            text: self
                .errors
                .iter()
                .map(|error| format!("⚠ {error}"))
                .collect::<Vec<_>>()
                .join("\n"),
            align_h: None,
        }));
        dialog.rows.extend(inner.rows);
        dialog
    }

    fn page_dialog(&self, page: ProjectPage) -> DialogDef {
        let (header, settings) = (&self.header, &self.settings);
        match page {
            ProjectPage::General => project_dialog(header, settings),
            ProjectPage::Storage => storage_dialog(header, settings),
            ProjectPage::Extras => {
                let mut dialog = project_extras_dialog(header, settings);
                if !self.areas.is_empty() {
                    let mut options = self.areas.clone();
                    let current = header.active_area_number.trim();
                    if !current.is_empty() && !options.iter().any(|number| number == current) {
                        options.insert(0, current.to_string());
                    }
                    let index = options
                        .iter()
                        .position(|number| *number == header.active_area_number)
                        .unwrap_or(0);
                    replace_control(
                        &mut dialog.rows,
                        "active_area_number",
                        DialogControl::Choice {
                            id: "active_area_number".to_string(),
                            label: t("dialog.active_area_number").to_string(),
                            options,
                            default_index: index,
                        },
                    );
                }
                dialog
            }
            ProjectPage::Cover => cover_dialog(header, settings),
            ProjectPage::Basis => design_basis_dialog(header, settings),
            ProjectPage::Dry => dry_dialog(header, settings),
        }
    }

    /// Take the shown page's values into the header/settings.
    fn read_page(&mut self, values: &HashMap<String, DialogValue>) -> Result<(), Vec<String>> {
        let errors = |errors: Vec<ValidationError>| {
            errors
                .into_iter()
                .map(|error| error.to_string())
                .collect::<Vec<_>>()
        };
        let (header, settings) = (&self.header, &self.settings);
        let (next_header, next_settings) = match self.page {
            ProjectPage::General => {
                parse_header_submitted(values, header, settings).map_err(errors)?
            }
            ProjectPage::Storage => parse_storage_submitted(values, header, settings),
            ProjectPage::Extras => {
                let mut values = values.clone();
                if let Some(DialogValue::Choice { text, .. }) = values.get("active_area_number") {
                    let text = text.clone();
                    values.insert("active_area_number".to_string(), DialogValue::Text(text));
                }
                parse_extras_submitted(&values, header, settings)
            }
            ProjectPage::Cover => (parse_cover_submitted(values, header), settings.clone()),
            ProjectPage::Basis => parse_submitted(values, header, settings).map_err(errors)?,
            ProjectPage::Dry => parse_dry_submitted(values, header, settings).map_err(errors)?,
        };
        self.header = next_header;
        self.settings = next_settings;
        Ok(())
    }

    /// A page button or a choice the page layout depends on. `None` when nothing changes.
    pub fn handle_event(&mut self, event: &DialogEvent) -> Option<DialogActionResponse> {
        if event.control_id == PROTECTION_ID {
            // Apply the window (with its checks), then open the matrix.
            OPEN_PROTECTION.with(|cell| cell.set(true));
            return Some(DialogActionResponse::Submit);
        }
        let target = ProjectPage::from_id(&event.control_id);
        let relayout = self.page == ProjectPage::General
            && matches!(
                event.control_id.as_str(),
                "standard" | "system" | "hazard_class" | "foam"
            );
        if target.is_none() && !relayout {
            return None;
        }
        match self.read_page(&event.current_values) {
            Ok(()) => {
                self.errors.clear();
                if let Some(page) = target {
                    self.page = page;
                }
                Some(DialogActionResponse::ReplaceDialog(Box::new(self.dialog())))
            }
            Err(errors) if target.is_some() => {
                // Stay on the page with the typed values; only the error line changes.
                let mut update = HashMap::new();
                update.insert(
                    ERRORS_ID.to_string(),
                    DialogValue::Text(
                        errors
                            .iter()
                            .map(|error| format!("⚠ {error}"))
                            .collect::<Vec<_>>()
                            .join("\n"),
                    ),
                );
                self.errors = errors;
                Some(DialogActionResponse::UpdateValues(update))
            }
            Err(_) => None,
        }
    }

    /// Apply: read the shown page, then check everything with the design-basis rules.
    fn apply(&mut self, values: &HashMap<String, DialogValue>) -> CommandStep {
        if let Err(errors) = self.read_page(values) {
            self.errors = errors;
            return CommandStep::NeedPoint;
        }
        if self.page != ProjectPage::Basis {
            let basis = default_values(&design_basis_dialog(&self.header, &self.settings));
            match parse_submitted(&basis, &self.header, &self.settings) {
                Ok((header, settings)) => {
                    self.header = header;
                    self.settings = settings;
                }
                Err(errors) => {
                    self.errors = errors.into_iter().map(|error| error.to_string()).collect();
                    self.page = ProjectPage::Basis;
                    return CommandStep::NeedPoint;
                }
            }
        }
        self.open = false;
        set_current_state(self.header.clone(), self.settings.clone());
        store_outcome(ProjectOutcome::Applied(
            Box::new(self.header.clone()),
            Box::new(self.settings.clone()),
        ));
        crate::command_line::dispatch("SPRI_PROJECT_APPLY")
    }
}

impl InteractiveCommand for ProjectWindow {
    fn prompt(&self) -> String {
        t("setup.project_prompt").to_string()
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
        self.open.then(|| self.dialog())
    }

    fn on_dialog_action(&mut self, event: DialogEvent) -> DialogActionResponse {
        self.handle_event(&event)
            .unwrap_or(DialogActionResponse::None)
    }

    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        match response {
            DialogResponse::Cancelled => {
                self.open = false;
                OPEN_PROTECTION.with(|cell| cell.set(false));
                CommandStep::Cancel
            }
            DialogResponse::Submitted(values) => self.apply(&values),
        }
    }
}

/// Replace the control `id` (anywhere in `rows`) with `control`.
fn replace_control(rows: &mut [DialogRow], id: &str, control: DialogControl) {
    fn walk(controls: &mut [DialogControl], id: &str, control: &DialogControl) -> bool {
        for slot in controls.iter_mut() {
            match slot {
                DialogControl::Row { controls, .. }
                | DialogControl::Column { controls, .. }
                | DialogControl::Fields { controls, .. } => {
                    if walk(controls, id, control) {
                        return true;
                    }
                }
                other if other.id() == Some(id) => {
                    *other = control.clone();
                    return true;
                }
                _ => {}
            }
        }
        false
    }
    for row in rows {
        if walk(&mut row.controls, id, &control) {
            return;
        }
    }
}

/// The values a dialog submits when nothing is changed (its defaults).
pub fn default_values(dialog: &DialogDef) -> HashMap<String, DialogValue> {
    fn walk(controls: &[DialogControl], out: &mut HashMap<String, DialogValue>) {
        for control in controls {
            match control {
                DialogControl::Text { id, default, .. } => {
                    out.insert(id.clone(), DialogValue::Text(default.clone()));
                }
                DialogControl::Number { id, default, .. } => {
                    out.insert(id.clone(), DialogValue::Number(*default));
                }
                DialogControl::Checkbox { id, default, .. } => {
                    out.insert(id.clone(), DialogValue::Bool(*default));
                }
                DialogControl::Choice {
                    id,
                    options,
                    default_index,
                    ..
                } => {
                    out.insert(
                        id.clone(),
                        DialogValue::Choice {
                            index: *default_index,
                            text: options.get(*default_index).cloned().unwrap_or_default(),
                        },
                    );
                }
                DialogControl::Color { id, default, .. } => {
                    out.insert(id.clone(), DialogValue::Color(*default));
                }
                DialogControl::FilePicker {
                    id, default_path, ..
                } => {
                    out.insert(id.clone(), DialogValue::FilePath(default_path.clone()));
                }
                DialogControl::Table { id, rows, .. } => {
                    out.insert(id.clone(), DialogValue::Table(rows.clone()));
                }
                DialogControl::Fields { id, controls, .. } => {
                    let mut inner = HashMap::new();
                    walk(controls, &mut inner);
                    out.insert(id.clone(), DialogValue::Fields(inner));
                }
                DialogControl::Row { controls, .. } | DialogControl::Column { controls, .. } => {
                    walk(controls, out)
                }
                _ => {}
            }
        }
    }
    let mut out = HashMap::new();
    for row in &dialog.rows {
        walk(&row.controls, &mut out);
    }
    out
}

fn report_project(host: &mut dyn HostApi, header: &ProjectHeader, settings: &PluginSettings) {
    let units = crate::units::current();
    let hazard = if header.hazard_class.is_empty() {
        "-"
    } else {
        &header.hazard_class
    };
    let velocity_limit = settings.effective_velocity_limit_m_s();
    let velocity = if velocity_limit > 0.0 {
        units.format(Quantity::Velocity, velocity_limit, 2)
    } else {
        t("setup.velocity_off").to_string()
    };
    host.push_info(&tf(
        "setup.project_summary",
        &[
            ("standard", &header.standard),
            ("system", &settings.system),
            ("hazard", &hazard),
            ("c_value", &format!("{:.1}", header.c_value_default)),
            (
                "density",
                &units.format(Quantity::Density, header.design_density_mm_min, 2),
            ),
            (
                "area",
                &units.format(Quantity::Area, header.design_area_m2, 1),
            ),
            ("velocity", &velocity),
        ],
    ));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_session_uses_water_defaults_and_vds() {
        let (header, settings) = current_state();
        assert_eq!(header.c_value_default, 120.0);
        assert_eq!(header.fluid_density.kg_m3(), 1000.0);
        assert_eq!(settings.standard, super::super::dialog::Standard::Vds);
        assert!((settings.effective_velocity_limit_m_s() - 10.0).abs() < 1e-12);
    }

    #[test]
    fn set_current_state_round_trips() {
        let (mut header, settings) = current_state();
        header.project_number = "round-trip".to_string();
        set_current_state(header.clone(), settings.clone());
        let (stored, stored_settings) = current_state();
        assert_eq!(stored, header);
        assert_eq!(stored_settings, settings);
    }
}
