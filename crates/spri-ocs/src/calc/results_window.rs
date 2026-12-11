//! Results window: a scrollable results panel plus the export flow.
//!
//! The host's plugin dialogs do not scroll long tables (the table's inner
//! `scrollable` has `height(Shrink)` and the modal is built with an unbounded
//! size cap), but dock panels do (`OpenCADStudio/src/ui/window/plugin_panel.rs`
//! wraps the body in `scrollable(...).height(Fill)`). The results window is
//! therefore a dock panel with the summary and the three report tables; its
//! **Export…** button starts [`ExportCommand`], a modal dialog that offers the
//! format and a host save-file picker (`DialogControl::FilePicker { save: true }`)
//! and asks again before overwriting an existing file.

use crate::i18n::{t, tf};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use ocs_plugin_api::dialog::{
    DialogControl, DialogDef, DialogResponse, DialogValue, PanelDef, TextStyle,
};
use ocs_plugin_api::host::{CommandStep, HostApi, InteractiveCommand};
use spri_model::Project;

use crate::calc::export::{self, ReportMeta, SupplyOutcome};
use crate::calc::export_formats::{self, ExportFormat, SummaryKind};
use crate::calc::report_doc::{Block, State};
use crate::calc::report_pages::{self, ReportOptions};
use crate::persist;

/// Results panel id and its toggle command.
pub const PANEL_ID: &str = "spri_results";
/// Command that opens/refreshes the results panel.
pub const PANEL_COMMAND: &str = "SPRI_RESULTS";
/// Command that opens the export dialog.
pub const EXPORT_COMMAND: &str = "SPRI_RESULTS_EXPORT";
/// Command that prints the outcome of the last export.
pub const EXPORT_RESULT_COMMAND: &str = "SPRI_RESULTS_EXPORT_RESULT";

/// Outcome of the last export, printed by [`EXPORT_RESULT_COMMAND`].
#[derive(Debug, Clone)]
struct ExportOutcome {
    format: ExportFormat,
    path: PathBuf,
    result: Result<(), String>,
}

thread_local! {

    // Per thread: the plugin runs on one thread; parallel tests must not share it.

    static LAST_EXPORT_CELL: &'static Mutex<Option<ExportOutcome>> = Box::leak(Box::new(Mutex::new(None)));

}

#[allow(non_snake_case)]
fn LAST_EXPORT() -> &'static Mutex<Option<ExportOutcome>> {
    LAST_EXPORT_CELL.with(|cell| *cell)
}

// Project whose output definition the export dialog just edited; persisted
// by [`print_last_export`] once the export command finishes.
thread_local! {
    // Per thread: the plugin runs on one thread; parallel tests must not share it.
    static EXPORT_PROJECT_CELL: &'static Mutex<Option<Project>> = Box::leak(Box::new(Mutex::new(None)));
}

#[allow(non_snake_case)]
fn EXPORT_PROJECT() -> &'static Mutex<Option<Project>> {
    EXPORT_PROJECT_CELL.with(|cell| *cell)
}

/// Build the results panel from stored results.
///
/// Layout: a verdict card with the supply design/operating/reserve grid, then
/// one titled card per summary block ([`export_formats::summary_sections`]),
/// the system and standard-check cards, warnings, and the result tables in
/// collapsed cards. Every figure comes from the same producers as the printed
/// report; this function only arranges them.
pub fn build_panel(project: &Project, meta: &ReportMeta) -> PanelDef {
    let tables = export_formats::report_tables(project);
    let sections = export_formats::summary_sections(project, meta);
    let section = |kind: SummaryKind| sections.iter().find(|section| section.kind == kind);
    let mut controls = Vec::new();

    if project
        .legacy
        .get(crate::calc::STALE_KEY)
        .and_then(|value| value.as_bool())
        .unwrap_or(false)
    {
        controls.push(styled(t("rw.results_stale"), TextStyle::Warning));
    }
    controls.push(row(vec![
        button("export", t("rw.export"), EXPORT_COMMAND),
        button("close", t("common.close"), "close"),
    ]));

    // Verdict card: the state in the title, the three supply points below.
    let outcome = crate::calc::export::supply_outcome(meta);
    let (symbol, verdict_style) = match outcome {
        SupplyOutcome::Sufficient { .. } => ("✔", TextStyle::Success),
        SupplyOutcome::Insufficient { .. } | SupplyOutcome::NoIntersection(_) => {
            ("✖", TextStyle::Danger)
        }
        SupplyOutcome::Undetermined => ("•", TextStyle::Muted),
    };
    let short_verdict =
        crate::calc::export::supply_verdict_text(meta, crate::calc::export::VerdictStyle::Short);
    let mut verdict = vec![styled(format!("{symbol}  {short_verdict}"), verdict_style)];
    // The same chart the printed diagram page carries: supply/pump curve,
    // system line, design point and operating point.
    if meta.diagram.is_some() {
        verdict.push(DialogControl::Svg {
            id: "rw_supply_chart".to_string(),
            svg: crate::calc::chart::render_curve_svg(project, meta),
            height: Some(CHART_HEIGHT_PX),
        });
    }
    if let Some(grid) = section(SummaryKind::SupplyPoints).and_then(|s| s.supply_grid()) {
        let names = [
            t("rw.point.design"),
            t("rw.point.operating"),
            t("rw.point.reserve"),
        ];
        verdict.push(table(
            "rw_supply_points",
            vec![
                t("rw.col.point").to_string(),
                t("rw.col.pressure").to_string(),
                t("rw.col.flow").to_string(),
            ],
            names
                .iter()
                .zip(grid)
                .map(|(name, (pressure, flow))| {
                    vec![name.to_string(), pressure.to_string(), flow.to_string()]
                })
                .collect(),
        ));
    }
    verdict.push(styled(
        crate::calc::export::supply_verdict_text(meta, crate::calc::export::VerdictStyle::Detailed),
        TextStyle::Normal,
    ));
    controls.push(card(
        "rw_verdict",
        format!("{symbol}  {short_verdict}"),
        verdict,
        false,
    ));

    // The report's own sections, in its order and with its titles:
    // The cover blocks, the pressure-loss table, then the
    // detail blocks (sprinklers, nodes, hydrants, density sprinklers,
    // warnings). The window adds only the verdict card above.
    controls.extend(block_cards(
        &crate::calc::export::cover_blocks(project, meta),
        "rw_cover",
        false,
    ));
    controls.push(card(
        "res_pipes_card",
        format!("{} ({})", tables.pipes.title, tables.pipes.rows.len()),
        vec![table(
            "res_pipes",
            tables.pipes.headers.clone(),
            tables.pipes.rows.clone(),
        )],
        true,
    ));
    controls.extend(block_cards(
        &crate::calc::export::detail_blocks(project),
        "rw_detail",
        true,
    ));

    let mut panel = PanelDef::new(PANEL_ID, t("rw.results"))
        .with_width(620.0)
        .with_command(PANEL_COMMAND);
    panel.controls = controls;
    panel
}

/// Map report blocks onto window cards: every heading opens a titled card,
/// the blocks below it become its tables and lines; the cover head becomes
/// the project card. Same order and titles as the printed report.
fn block_cards(blocks: &[Block], prefix: &str, collapsed: bool) -> Vec<DialogControl> {
    let mut cards = Vec::new();
    let mut title: Option<String> = None;
    let mut content: Vec<DialogControl> = Vec::new();
    let flush = |cards: &mut Vec<DialogControl>,
                 title: &mut Option<String>,
                 content: &mut Vec<DialogControl>| {
        if let Some(heading) = title.take() {
            let id = format!("{prefix}_{}", cards.len());
            cards.push(card(&id, heading, std::mem::take(content), collapsed));
        }
    };
    for (index, block) in blocks.iter().enumerate() {
        let id = format!("{prefix}_{index}");
        match block {
            Block::CoverHead(head) => {
                flush(&mut cards, &mut title, &mut content);
                // The project card prints the cover in report order: the
                // three-line header blocks first (Errichter, Betreiber,
                // Projekt-Nr., Gebäude), then the meta grid and fields.
                let mut rows: Vec<(String, String)> = Vec::new();
                for (heading, lines) in &head.addresses {
                    rows.push((heading.clone(), lines.join(" / ")));
                }
                rows.extend(head.meta.clone());
                rows.extend(
                    head.fields
                        .iter()
                        .map(|figure| (figure.label.clone(), figure.value_with_unit())),
                );
                let mut controls = vec![kv_table(&id, &rows)];
                for spans in &head.checks {
                    controls.push(info(spans.join("   ")));
                }
                cards.push(card(
                    &format!("{prefix}_project"),
                    t("rw.card.project").to_string(),
                    controls,
                    false,
                ));
            }
            Block::Heading(text) => {
                flush(&mut cards, &mut title, &mut content);
                title = Some(text.clone());
            }
            Block::Figures(figures) => content.push(kv_table(
                &id,
                &figures
                    .iter()
                    .map(|figure| (figure.label.clone(), figure.value_with_unit()))
                    .collect::<Vec<_>>(),
            )),
            Block::Plain(rows) => content.push(kv_table(&id, rows)),
            Block::Verdict { state, text } => content.push(styled(
                text.clone(),
                match state {
                    State::Ok => TextStyle::Success,
                    State::Bad => TextStyle::Danger,
                    State::Unknown => TextStyle::Muted,
                },
            )),
            Block::Note(text) | Block::Text(text) => content.push(info(text.clone())),
            Block::Table(doc_table) => content.push(table(
                &id,
                doc_table.headers.clone(),
                doc_table
                    .rows
                    .iter()
                    .map(|row| row.cells.iter().map(|cell| cell.joined()).collect())
                    .collect(),
            )),
        }
    }
    flush(&mut cards, &mut title, &mut content);
    cards
}

/// Logical height of the supply chart in the window (the SVG keeps its
/// aspect ratio inside it).
const CHART_HEIGHT_PX: f32 = 280.0;

/// Text with an emphasis style (plugin API).
fn styled(text: impl Into<String>, style: TextStyle) -> DialogControl {
    DialogControl::StyledText {
        text: text.into(),
        style,
        align_h: None,
    }
}

/// A titled, bordered, collapsible card.
fn card(id: &str, title: String, controls: Vec<DialogControl>, collapsed: bool) -> DialogControl {
    DialogControl::Fields {
        id: id.to_string(),
        title: Some(title),
        controls,
        collapsed,
    }
}

/// A read-only table (no add/delete rows).
fn table(id: &str, headers: Vec<String>, rows: Vec<Vec<String>>) -> DialogControl {
    DialogControl::Table {
        id: id.to_string(),
        label: None,
        headers,
        rows,
        allow_add: false,
        allow_delete: false,
    }
}

/// A two-column item/value table.
fn kv_table(id: &str, rows: &[(String, String)]) -> DialogControl {
    table(
        id,
        vec![t("rw.col.item").to_string(), t("rw.col.value").to_string()],
        rows.iter()
            .map(|(label, value)| vec![label.clone(), value.clone()])
            .collect(),
    )
}

/// Show/refresh the results window for `project`.
pub fn show(host: &mut dyn HostApi, project: &Project) {
    let meta = report_meta(host, project);
    let panel = build_panel(project, &meta);
    if host.register_panel(panel) {
        let _ = host.toggle_panel(PANEL_ID, Some(true));
    } else {
        host.push_info(t("rw.this_host_cannot_show_dock"));
    }
}

/// Report host-side facts a results export needs.
pub fn report_meta(host: &dyn HostApi, project: &Project) -> ReportMeta {
    let drawing_path = host.document_path(host.tab_id());
    let results = project.results.as_ref();
    let figures = results
        .map(|results| export::supply_figures(project, results))
        .unwrap_or_default();
    ReportMeta {
        drawing_file: drawing_path
            .as_deref()
            .and_then(Path::file_name)
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default(),
        generated_at: generated_at_now(),
        available_bar: figures.available_bar,
        required_bar: figures.required_bar,
        supply_flow_l_min: figures.flow_l_min,
        pumps: figures.pumps.clone(),
        valve_kind: crate::calc::valve_kind(project),
        diagram: figures.diagram.clone(),
    }
}

/// `SPRI_RESULTS_EXPORT`: open the export dialog for the stored results.
pub fn start_export(host: &mut dyn HostApi) {
    let project = match persist::load_project(host) {
        Ok(Some(project)) => project,
        Ok(None) => {
            host.push_info(t("rw.the_drawing_has_no_project"));
            return;
        }
        Err(error) => {
            host.push_error(&tf("rw.text", &[("error", &error)]));
            return;
        }
    };
    if project.results.is_none() {
        host.push_info(t("rw.no_stored_results_run_spri"));
        return;
    }
    let meta = report_meta(host, &project);
    let default_path = default_export_path(host, ExportFormat::Pdf);
    crate::interactive::start(
        host,
        Box::new(ExportCommand::new(project, meta, default_path)),
    );
}

/// `SPRI_RESULTS_EXPORT_RESULT`: print the outcome of the last export.
pub fn print_last_export(host: &mut dyn HostApi) {
    // Persist the typed start pages / page flags edited in the export dialog.
    if let Some(project) = EXPORT_PROJECT()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .take()
    {
        if let Err(error) = persist::save_project(host, &project) {
            host.push_error(&tf("rw.text", &[("error", &error)]));
        }
    }
    let outcome = LAST_EXPORT()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .take();
    match outcome {
        Some(ExportOutcome {
            format,
            path,
            result: Ok(()),
        }) => host.push_info(&tf(
            "rw.wrote",
            &[("display", &path.display()), ("label", &format.label())],
        )),
        Some(ExportOutcome {
            format,
            path,
            result: Err(error),
        }) => host.push_error(&tf(
            "rw.cannot_write",
            &[
                ("display", &path.display()),
                ("label", &format.label()),
                ("error", &error),
            ],
        )),
        None => host.push_info(t("rw.no_export_was_pending")),
    }
}

/// Derive the default export path from the drawing path (or the home folder).
pub fn default_export_path(host: &dyn HostApi, format: ExportFormat) -> PathBuf {
    let drawing = host.document_path(host.tab_id());
    let directory = drawing
        .as_deref()
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .or_else(home_directory)
        .unwrap_or_else(|| PathBuf::from("."));
    let stem = drawing
        .as_deref()
        .and_then(Path::file_stem)
        .map(|stem| stem.to_string_lossy().into_owned())
        .filter(|stem| !stem.is_empty())
        .unwrap_or_else(|| "drawing".to_string());
    directory.join(format!("{stem}_hydraulics.{}", format.extension()))
}

/// Normalise the path typed into the export dialog to `format`'s extension.
pub fn normalize_export_path(raw: &Path, format: ExportFormat) -> PathBuf {
    if raw.as_os_str().is_empty() {
        return raw.to_path_buf();
    }
    let mut path = raw.to_path_buf();
    if path.extension().and_then(|extension| extension.to_str()) != Some(format.extension()) {
        path.set_extension(format.extension());
    }
    path
}

/// Interactive export dialog (format + host save-file picker, overwrite ask).
pub struct ExportCommand {
    project: Project,
    meta: ReportMeta,
    default_path: PathBuf,
    options: ReportOptions,
    stage: ExportStage,
    /// Open the written file in the system viewer (the page preview: pages, zoom, print).
    open_after: bool,
}

#[derive(Debug, Clone)]
enum ExportStage {
    Choose,
    Confirm { format: ExportFormat, path: PathBuf },
    Done,
}

impl ExportCommand {
    /// New command with the path shown in the save picker.
    pub fn new(project: Project, meta: ReportMeta, default_path: PathBuf) -> Self {
        let options = ReportOptions::from_project(&project);
        Self {
            project,
            meta,
            default_path,
            options,
            stage: ExportStage::Choose,
            open_after: true,
        }
    }

    fn write_and_finish(&mut self, format: ExportFormat, path: &Path) -> CommandStep {
        let result = write_export(format, &self.project, &self.meta, path);
        if result.is_ok() && self.open_after {
            open_in_viewer(path);
        }
        *EXPORT_PROJECT()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(self.project.clone());
        *LAST_EXPORT()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(ExportOutcome {
            format,
            path: path.to_path_buf(),
            result,
        });
        self.stage = ExportStage::Done;
        crate::command_line::dispatch(EXPORT_RESULT_COMMAND)
    }
}

impl InteractiveCommand for ExportCommand {
    fn prompt(&self) -> String {
        t("rw.export_the_results_choose_a").to_string()
    }

    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }

    fn on_enter(&mut self) -> CommandStep {
        CommandStep::Done
    }

    fn modal_dialog(&self) -> Option<DialogDef> {
        match &self.stage {
            ExportStage::Choose => Some(
                export_dialog(&self.default_path, &self.options).with_control(
                    DialogControl::Checkbox {
                        id: "open_after".to_string(),
                        label: t("rw.open_after").to_string(),
                        default: self.open_after,
                    },
                ),
            ),
            ExportStage::Confirm { path, .. } => Some(overwrite_dialog(path)),
            ExportStage::Done => None,
        }
    }

    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        let stage = std::mem::replace(&mut self.stage, ExportStage::Done);
        match stage {
            ExportStage::Choose => match response {
                DialogResponse::Cancelled => CommandStep::Done,
                DialogResponse::Submitted(values) => {
                    let format = match values.get("format") {
                        Some(DialogValue::Choice { index, .. }) => {
                            ExportFormat::from_choice_index(*index)
                        }
                        _ => ExportFormat::Pdf,
                    };
                    let raw = match values.get("path") {
                        Some(DialogValue::FilePath(path)) if !path.trim().is_empty() => {
                            PathBuf::from(path.trim())
                        }
                        _ => self.default_path.clone(),
                    };
                    let path = normalize_export_path(&raw, format);
                    // Only an explicit tick opens a viewer (the dialog always sends the box).
                    self.open_after =
                        matches!(values.get("open_after"), Some(DialogValue::Bool(true)));
                    // Output definition (C4): one checkbox per page plus the
                    // start page, stored in the project record.
                    self.options = self.options.with_dialog_values(&values);
                    self.options.store_in_project(&mut self.project);
                    if path.exists() {
                        self.stage = ExportStage::Confirm {
                            format,
                            path: path.clone(),
                        };
                        // Keep the command alive so the host shows the next dialog.
                        CommandStep::NeedPoint
                    } else {
                        self.write_and_finish(format, &path)
                    }
                }
            },
            ExportStage::Confirm { format, path } => match response {
                DialogResponse::Submitted(_) => self.write_and_finish(format, &path),
                DialogResponse::Cancelled => CommandStep::Done,
            },
            ExportStage::Done => CommandStep::Done,
        }
    }
}

/// Open `path` with the desktop's default application (the PDF viewer shows the report's
/// pages with zoom, full screen and printing). Best effort: a missing opener is silent.
fn open_in_viewer(path: &Path) {
    #[cfg(target_os = "windows")]
    let mut command = {
        let mut command = std::process::Command::new("cmd");
        command.args(["/C", "start", ""]);
        command
    };
    #[cfg(target_os = "macos")]
    let mut command = std::process::Command::new("open");
    #[cfg(all(unix, not(target_os = "macos")))]
    let mut command = std::process::Command::new("xdg-open");
    if std::env::var_os("SPRI_NO_VIEWER").is_some() {
        return;
    }
    let _ = command
        .arg(path)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
}

fn write_export(
    format: ExportFormat,
    project: &Project,
    meta: &ReportMeta,
    path: &Path,
) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| {
            tf(
                "rw.cannot_create",
                &[("display", &parent.display()), ("error", &error)],
            )
        })?;
    }
    let bytes = export_formats::write(format, project, meta).map_err(|error| error.to_string())?;
    std::fs::write(path, bytes).map_err(|error| {
        tf(
            "rw.cannot_write_2",
            &[("display", &path.display()), ("error", &error)],
        )
    })
}

fn export_dialog(default_path: &Path, options: &ReportOptions) -> DialogDef {
    DialogDef::new(t("rw.export_results"))
        .width(640.0)
        .submit_label(t("common.export"))
        .cancel_label(t("common.cancel"))
        .with_control(info(t("rw.choose_a_format_and_a")))
        .with_control(DialogControl::Choice {
            id: "format".to_string(),
            label: t("rw.format").to_string(),
            options: ExportFormat::choice_labels(),
            default_index: 0,
        })
        .with_control(DialogControl::FilePicker {
            id: "path".to_string(),
            label: t("rw.file").to_string(),
            default_path: default_path.display().to_string(),
            filter_name: t("rw.result_export").to_string(),
            extensions: ExportFormat::ALL
                .iter()
                .map(|format| format.extension().to_string())
                .collect(),
            save: true,
        })
        .with_control(DialogControl::Column {
            controls: report_pages::ReportOptions::dialog_controls(options),
            align_h: None,
            align_v: None,
        })
}

fn overwrite_dialog(path: &Path) -> DialogDef {
    DialogDef::new(t("rw.overwrite_existing_file"))
        .width(520.0)
        .submit_label(t("common.overwrite"))
        .cancel_label(t("common.cancel"))
        .with_control(info(tf(
            "rw.the_file_already_exists_overwrite",
            &[("display", &path.display())],
        )))
}

fn info(text: impl Into<String>) -> DialogControl {
    DialogControl::InfoText {
        text: text.into(),
        align_h: None,
    }
}

fn button(id: &str, label: &str, action: &str) -> DialogControl {
    DialogControl::Button {
        id: id.to_string(),
        label: label.to_string(),
        action: Some(action.to_string()),
        align_h: None,
        width: None,
    }
}

fn row(controls: Vec<DialogControl>) -> DialogControl {
    DialogControl::Row {
        controls,
        align_h: None,
        align_v: None,
    }
}

fn home_directory() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .filter(|path| !path.as_os_str().is_empty())
}

/// Current UTC time as `YYYY-MM-DD HH:MM:SS UTC`.
fn generated_at_now() -> String {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0);
    let days = (seconds / 86_400) as i64;
    let time = seconds % 86_400;
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02} UTC",
        time / 3_600,
        (time % 3_600) / 60,
        time % 60
    )
}

/// Howard Hinnant's `civil_from_days` (days since 1970-01-01 → date).
fn civil_from_days(days_since_epoch: i64) -> (i32, u32, u32) {
    let z = days_since_epoch + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let day_of_era = z - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let mp = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { year + 1 } else { year };
    (year as i32, month as u32, day as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn export_path_takes_the_format_extension() {
        let path = normalize_export_path(Path::new("/tmp/report.pdf"), ExportFormat::Xlsx);
        assert_eq!(path, PathBuf::from("/tmp/report.xlsx"));
        let path = normalize_export_path(Path::new("/tmp/report"), ExportFormat::Csv);
        assert_eq!(path, PathBuf::from("/tmp/report.csv"));
    }

    #[test]
    fn civil_date_matches_a_known_day() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(20_000), (2024, 10, 4));
    }

    #[test]
    fn window_shows_every_field_of_the_shared_report_model() {
        let mut project = Project::new();
        project.header.project_number = "P-1".to_string();
        project.header.standard = "VdS CEA 4001".to_string();
        project.header.hazard_class = "OH1".to_string();
        project.header.design_area_m2 = 72.0;
        project.header.design_density_mm_min = 5.0;
        project.header.storage_class = "Class 3".to_string();
        project.header.storage_type = "palletized".to_string();
        let meta = ReportMeta::default();
        let panel = build_panel(&project, &meta);
        let (cards, tables) = walk_panel(&panel.controls);
        // The window shows the printed report's own blocks:
        // every figure of the cover and detail blocks is one row of a card
        // table, and every report table is a window table.
        let rows: Vec<&Vec<String>> = tables.iter().flat_map(|(_, rows)| rows.iter()).collect();
        let has = |label: &str, value: &str| {
            rows.iter()
                .any(|row| row.len() == 2 && row[0] == label && row[1] == value)
        };
        let mut report_tables = 0;
        for block in crate::calc::export::cover_blocks(&project, &meta)
            .iter()
            .chain(crate::calc::export::detail_blocks(&project).iter())
        {
            match block {
                Block::CoverHead(head) => {
                    for (label, value) in &head.meta {
                        assert!(has(label, value), "window misses {label}: {value}");
                    }
                }
                Block::Figures(figures) => {
                    for figure in figures {
                        let value = figure.value_with_unit();
                        assert!(
                            has(&figure.label, &value),
                            "window misses {}: {value}",
                            figure.label
                        );
                    }
                }
                Block::Plain(plain) => {
                    for (label, value) in plain {
                        assert!(has(label, value), "window misses {label}: {value}");
                    }
                }
                Block::Table(_) => report_tables += 1,
                _ => {}
            }
        }
        // Every report table plus the pressure-loss table and the window's
        // own key/value tables.
        assert!(tables.len() > report_tables, "{} tables", tables.len());
        assert!(tables.iter().any(|(id, _)| id == "res_pipes"));
        // The verdict card comes first, ahead of the report's sections.
        assert_eq!(cards.first().map(|(id, _)| id.as_str()), Some("rw_verdict"));
        // The pressure-loss table and the detail tables start collapsed so the
        // summary stays on screen.
        assert!(cards
            .iter()
            .any(|(card, collapsed)| card == "res_pipes_card" && *collapsed));
        assert!(cards
            .iter()
            .filter(|(card, _)| card.starts_with("rw_detail"))
            .all(|(_, collapsed)| *collapsed));
    }

    /// `(card id, collapsed)` in order, and `(table id, rows)` in order.
    #[allow(clippy::type_complexity)]
    fn walk_panel(
        controls: &[DialogControl],
    ) -> (Vec<(String, bool)>, Vec<(String, Vec<Vec<String>>)>) {
        fn walk(
            controls: &[DialogControl],
            cards: &mut Vec<(String, bool)>,
            tables: &mut Vec<(String, Vec<Vec<String>>)>,
        ) {
            for control in controls {
                match control {
                    DialogControl::Fields {
                        id,
                        controls,
                        collapsed,
                        ..
                    } => {
                        cards.push((id.clone(), *collapsed));
                        walk(controls, cards, tables);
                    }
                    DialogControl::Row { controls, .. }
                    | DialogControl::Column { controls, .. } => walk(controls, cards, tables),
                    DialogControl::Table { id, rows, .. } => {
                        tables.push((id.clone(), rows.clone()))
                    }
                    _ => {}
                }
            }
        }
        let (mut cards, mut tables) = (Vec::new(), Vec::new());
        walk(controls, &mut cards, &mut tables);
        (cards, tables)
    }

    #[test]
    fn supply_grid_pivots_the_six_supply_rows() {
        let section = export_formats::SummarySection {
            kind: SummaryKind::SupplyPoints,
            rows: ["p1", "p2", "p3", "q1", "q2", "q3"]
                .iter()
                .map(|value| (String::new(), value.to_string()))
                .collect(),
        };
        assert_eq!(
            section.supply_grid(),
            Some([("p1", "q1"), ("p2", "q2"), ("p3", "q3")])
        );
    }
    #[test]
    fn export_dialog_has_one_checkbox_per_report_page_and_the_start_page() {
        let dialog = export_dialog(Path::new("/tmp/report.pdf"), &ReportOptions::default());
        fn walk(controls: &[DialogControl], ids: &mut Vec<String>) {
            for control in controls {
                match control {
                    DialogControl::Checkbox { id, .. } | DialogControl::Number { id, .. } => {
                        ids.push(id.clone())
                    }
                    DialogControl::Row { controls, .. }
                    | DialogControl::Column { controls, .. }
                    | DialogControl::Fields { controls, .. } => walk(controls, ids),
                    _ => {}
                }
            }
        }
        let mut ids = Vec::new();
        for row in &dialog.rows {
            walk(&row.controls, &mut ids);
        }
        assert!(ids.iter().any(|id| id == "report_results_start_page"));
        assert!(ids.iter().any(|id| id == "report_pipe_list_start_page"));
        for flag in 1..=report_pages::PAGE_FLAG_COUNT {
            let id = format!("report_page_{flag}");
            assert!(ids.contains(&id), "output definition misses {id}: {ids:?}");
        }
    }
    #[test]
    fn export_dialog_writes_the_typed_start_pages_into_the_project_header() {
        use std::collections::HashMap;
        let project = Project::new();
        let mut command = ExportCommand::new(
            project,
            ReportMeta::default(),
            std::env::temp_dir().join("parity-c-start-pages.pdf"),
        );
        let mut values = HashMap::new();
        values.insert(
            "report_results_start_page".to_string(),
            DialogValue::Number(5.0),
        );
        values.insert(
            "report_pipe_list_start_page".to_string(),
            DialogValue::Number(9.0),
        );
        values.insert(
            "format".to_string(),
            DialogValue::Choice {
                index: 0,
                text: "PDF".to_string(),
            },
        );
        values.insert(
            "path".to_string(),
            DialogValue::FilePath(
                std::env::temp_dir()
                    .join("parity-c-start-pages.pdf")
                    .display()
                    .to_string(),
            ),
        );
        command.on_dialog_response(DialogResponse::Submitted(values));
        assert_eq!(command.project.header.results_start_page, 5);
        assert_eq!(command.project.header.pipe_list_start_page, 9);
        assert!(!command.project.legacy.contains_key("ocs.report.start_page"));
    }
}
