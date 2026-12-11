//! Project-owned table data: library comparison, the
//! acknowledge action and the explicit update-from-library command.
//!
//! The calculation never uses the library. These commands are the only place
//! that reads it after a table was chosen, and they never write without an
//! explicit command.

use ocs_plugin_api::dialog::{
    DialogActionResponse, DialogControl, DialogDef, DialogEvent, DialogResponse, TextStyle,
};
use ocs_plugin_api::host::{CommandStep, HostApi, InteractiveCommand};

use crate::i18n::{t, tf};

use spri_model::{Acknowledgement, Project, TableSource};

use super::{Feature, Group, Tool};

/// The table-data feature (ribbon group **Catalogs**).
pub static FEATURE: Feature = Feature {
    name: "tables",
    commands: &[
        "SPRI_TABLES_CHECK",
        "SPRI_TABLES_UPDATE",
        "SPRI_TABLES_UPDATE_APPLY",
        "SPRI_TABLES_KEEP",
    ],
    dispatch,
    tools: &[Tool {
        group: Group::Catalogs,
        command: "SPRI_TABLES_CHECK",
        label: "ribbon.tables",
        icon: include_bytes!("../../icons/pump_catalog.svg"),
        large: false,
    }],
};

fn project(host: &mut dyn HostApi) -> Result<Project, String> {
    crate::persist::load_project(host)
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "no project record".to_string())
}

fn library() -> Result<spri_catalog::AequivalFile, String> {
    let user_tables = super::aequival_manager::load_user_library();
    if crate::persist::load_aequival_library().is_none() && user_tables.tables.is_empty() {
        return Err(
            "no AEQUIVAL library configured (SPRI_AEQUIVAL, the OpenSprink data directory, \
             or a user table in SPRI_AEQUIVAL)"
                .to_string(),
        );
    }
    // User tables are merged by their own id, so SPRI_TABLES_UPDATE finds a
    // project copied from the user library (`TableSource::Aequival`).
    Ok(super::aequival_manager::library_with_user_tables())
}

/// A one-line notice for the project-open/calculation preflight. Suppressed
/// after the user acknowledged the exact library state.
pub(crate) fn notice(project: &Project) -> Option<String> {
    let library = super::aequival_manager::library_with_user_tables();
    let status = spri_catalog::project_tables::check_equivalent(project, &library);
    if !matches!(status, spri_catalog::TableStatus::Different(_)) {
        return None;
    }
    let snapshot = project.tables.equivalent_length.as_ref()?;
    let TableSource::Aequival { table_id, .. } = snapshot.provenance.source else {
        return None;
    };
    let library_table = library.tables.iter().find(|table| table.id == table_id)?;
    let library_snapshot = spri_catalog::project_tables::from_equivalent_table(
        library_table,
        TableSource::Aequival {
            file: "AEQUIVAL.dat".to_string(),
            table_id,
        },
        "library",
        "notice",
    );
    let acknowledged = snapshot
        .provenance
        .acknowledged
        .as_ref()
        .is_some_and(|ack| {
            ack.project_hash == snapshot.provenance.content_hash
                && ack.library_hash == library_snapshot.provenance.content_hash
        });
    if acknowledged {
        return None;
    }
    Some(format!(
        "SPRI_TABLES: project table '{}' differs from the library ({}); \
         run SPRI_TABLES_UPDATE to review, or SPRI_TABLES_KEEP to keep the project values",
        snapshot.provenance.name,
        spri_catalog::project_tables::status_text(&status)
    ))
}

fn diff_text(project: &Project) -> Result<String, String> {
    let library = library()?;
    let status = spri_catalog::project_tables::check_equivalent(project, &library);
    match status {
        spri_catalog::TableStatus::Same => {
            Ok("Table data matches the library; nothing to update.".to_string())
        }
        spri_catalog::TableStatus::NoSource => Ok(
            "The project table has no AEQUIVAL source; it cannot be updated from the library."
                .to_string(),
        ),
        spri_catalog::TableStatus::LibraryMissing => {
            Ok("The project table's AEQUIVAL source is not in the current library.".to_string())
        }
        spri_catalog::TableStatus::Different(changes) => {
            let mut text = format!(
                "Project table differs from the library: {} change(s). Review before applying:\n",
                changes.len()
            );
            for change in changes.iter().take(40) {
                text.push_str(&format!(
                    "  {} / {}: project {} -> library {}\n",
                    change.subject, change.field, change.project, change.library
                ));
            }
            if changes.len() > 40 {
                text.push_str(&format!("  … {} more\n", changes.len() - 40));
            }
            text.push_str("Run SPRI_TABLES_UPDATE_APPLY to apply, or SPRI_TABLES_KEEP to keep the project values.");
            Ok(text)
        }
    }
}

fn apply(host: &mut dyn HostApi) -> bool {
    let mut project = match project(host) {
        Ok(project) => project,
        Err(error) => {
            host.push_error(&format!("SPRI_TABLES: {error}"));
            return true;
        }
    };
    let library = match library() {
        Ok(library) => library,
        Err(error) => {
            host.push_error(&format!("SPRI_TABLES: {error}"));
            return true;
        }
    };
    match spri_catalog::project_tables::update_equivalent_from_library(&mut project, &library) {
        Ok(changed) => {
            project.sync_derived_inner_diameters();
            if let Err(error) = crate::persist::save_project(host, &project) {
                host.push_error(&format!("SPRI_TABLES: cannot save: {error}"));
                return true;
            }
            host.push_info(&format!(
                "SPRI_TABLES: updated the project table from the library ({changed} field(s)); \
                 stored results are now marked with the previous table hash"
            ));
        }
        Err(error) => host.push_error(&format!("SPRI_TABLES: {error}")),
    }
    true
}

fn keep(host: &mut dyn HostApi) -> bool {
    let mut project = match project(host) {
        Ok(project) => project,
        Err(error) => {
            host.push_error(&format!("SPRI_TABLES: {error}"));
            return true;
        }
    };
    let library = match library() {
        Ok(library) => library,
        Err(error) => {
            host.push_error(&format!("SPRI_TABLES: {error}"));
            return true;
        }
    };
    let Some(snapshot) = project.tables.equivalent_length.as_mut() else {
        host.push_info("SPRI_TABLES: no project table to acknowledge");
        return true;
    };
    let TableSource::Aequival { table_id, .. } = snapshot.provenance.source else {
        host.push_info("SPRI_TABLES: table has no library source to acknowledge");
        return true;
    };
    let Some(table) = library.tables.iter().find(|table| table.id == table_id) else {
        host.push_info("SPRI_TABLES: library source is not available");
        return true;
    };
    let library_snapshot = spri_catalog::project_tables::from_equivalent_table(
        table,
        TableSource::Aequival {
            file: "AEQUIVAL.dat".to_string(),
            table_id,
        },
        "library",
        "notice",
    );
    snapshot.provenance.acknowledged = Some(Acknowledgement {
        project_hash: snapshot.provenance.content_hash.clone(),
        library_hash: library_snapshot.provenance.content_hash,
        at_unix_s: spri_model::now_unix_s(),
    });
    if let Err(error) = crate::persist::save_project(host, &project) {
        host.push_error(&format!("SPRI_TABLES: cannot save: {error}"));
    } else {
        host.push_info(
            "SPRI_TABLES: project values kept; the notice is acknowledged for this library state",
        );
    }
    true
}

fn dispatch(host: &mut dyn HostApi, cmd: &str) -> bool {
    let command = cmd.split_whitespace().next().unwrap_or("");
    match command {
        "SPRI_TABLES_CHECK" => {
            match project(host) {
                Ok(project) => {
                    crate::interactive::start(host, Box::new(TablesCommand::new(&project)))
                }
                Err(_) => host.push_info(t("tables.no_project")),
            }
            true
        }
        "SPRI_TABLES_UPDATE" => {
            match project(host) {
                Ok(project) => match diff_text(&project) {
                    Ok(text) => {
                        for line in text.lines() {
                            host.push_info(line);
                        }
                    }
                    Err(error) => host.push_error(&format!("SPRI_TABLES: {error}")),
                },
                Err(error) => host.push_error(&format!("SPRI_TABLES: {error}")),
            }
            true
        }
        "SPRI_TABLES_UPDATE_APPLY" => apply(host),
        "SPRI_TABLES_KEEP" => keep(host),
        _ => false,
    }
}

// ---------------------------------------------------------------------------
// The Table data window
// ---------------------------------------------------------------------------

/// Human description of a table source.
fn source_text(source: &TableSource) -> String {
    match source {
        TableSource::Aequival { table_id, .. } => tf("tables.source_aequival", &[("id", table_id)]),
        TableSource::OpenTable { file, .. } => tf("tables.source_open", &[("file", file)]),
        TableSource::BuiltIn { table_id } => tf("tables.source_builtin", &[("id", table_id)]),
        TableSource::PipeVariant { standard, series } => format!("{standard} ({series})"),
        TableSource::PumpCatalog { pump_id, .. } => tf("tables.source_pump", &[("id", pump_id)]),
        TableSource::PremixCatalog { premix_id, .. } => {
            tf("tables.source_premix", &[("id", premix_id)])
        }
        TableSource::Standard {
            standard,
            hazard_class,
        } => format!("{standard} · {hazard_class}"),
        TableSource::SprinklerCatalog { name } => name.clone(),
        TableSource::Manual { note } => tf("tables.source_manual", &[("note", note)]),
        #[allow(unreachable_patterns)]
        _ => String::new(),
    }
}

/// What the equivalent-length table looks like against the library.
#[derive(Debug, Clone, PartialEq)]
enum Comparison {
    /// No equivalent-length table in the project.
    NoTable,
    /// The table does not come from the AEQUIVAL library (built-in / open table / manual).
    NotFromLibrary,
    /// No library is configured to compare with.
    NoLibrary,
    /// The table's library source is not in the library.
    SourceMissing,
    Same,
    /// The differences, as text lines.
    Different(Vec<String>),
}

fn compare(project: &Project) -> Comparison {
    let Some(snapshot) = project.tables.equivalent_length.as_ref() else {
        return Comparison::NoTable;
    };
    if !matches!(snapshot.provenance.source, TableSource::Aequival { .. }) {
        return Comparison::NotFromLibrary;
    }
    let Ok(library) = library() else {
        return Comparison::NoLibrary;
    };
    match spri_catalog::project_tables::check_equivalent(project, &library) {
        spri_catalog::TableStatus::Same => Comparison::Same,
        spri_catalog::TableStatus::NoSource => Comparison::NotFromLibrary,
        spri_catalog::TableStatus::LibraryMissing => Comparison::SourceMissing,
        spri_catalog::TableStatus::Different(changes) => Comparison::Different(
            changes
                .iter()
                .map(|change| {
                    tf(
                        "tables.change",
                        &[
                            ("subject", &change.subject),
                            ("field", &change.field),
                            ("project", &change.project),
                            ("library", &change.library),
                        ],
                    )
                })
                .collect(),
        ),
    }
}

/// The project's table data (Tabellendaten): which tables the project carries, where they came
/// from, and how the equivalent-length table compares with the library, with Update and Keep
/// buttons when they differ.
pub struct TablesCommand {
    lines: Vec<(String, TextStyle)>,
    comparison: Comparison,
    /// The command a button chose (`SPRI_TABLES_UPDATE_APPLY` / `SPRI_TABLES_KEEP`).
    chosen: Option<&'static str>,
    open: bool,
}

impl TablesCommand {
    /// The window for `project`.
    pub fn new(project: &Project) -> Self {
        let mut lines = Vec::new();
        let heading = |lines: &mut Vec<(String, TextStyle)>, key: &'static str| {
            lines.push((t(key).to_string(), TextStyle::Heading));
        };
        let tables = &project.tables;
        heading(&mut lines, "tables.equivalent");
        match &tables.equivalent_length {
            Some(snapshot) => {
                lines.push((snapshot.provenance.name.clone(), TextStyle::Strong));
                lines.push((
                    tf(
                        "tables.taken",
                        &[
                            ("source", &source_text(&snapshot.provenance.source)),
                            ("rows", &snapshot.rows.len()),
                            ("by", &snapshot.provenance.taken_by),
                        ],
                    ),
                    TextStyle::Muted,
                ));
            }
            None => lines.push((t("tables.none").to_string(), TextStyle::Muted)),
        }
        heading(&mut lines, "tables.pipes");
        if tables.pipe_variants.is_empty() {
            lines.push((t("tables.none").to_string(), TextStyle::Muted));
        }
        for variant in &tables.pipe_variants {
            lines.push((
                tf(
                    "tables.pipe_line",
                    &[
                        ("standard", &variant.standard),
                        ("series", &variant.series),
                        ("rows", &variant.rows.len()),
                    ],
                ),
                TextStyle::Normal,
            ));
        }
        if !tables.pumps.is_empty() {
            heading(&mut lines, "tables.pumps");
            for pump in &tables.pumps {
                lines.push((
                    tf(
                        "tables.pump_line",
                        &[("name", &pump.name), ("points", &pump.curve.len())],
                    ),
                    TextStyle::Normal,
                ));
            }
        }
        if !tables.premix.is_empty() {
            heading(&mut lines, "tables.premix");
            for premix in &tables.premix {
                lines.push((premix.provenance.name.clone(), TextStyle::Normal));
            }
        }
        if let Some(basis) = &tables.standard_basis {
            heading(&mut lines, "tables.standard");
            lines.push((
                format!("{} · {}", basis.standard, basis.hazard_class),
                TextStyle::Normal,
            ));
        }
        if !tables.unresolved.is_empty() {
            heading(&mut lines, "tables.unresolved");
            for unresolved in &tables.unresolved {
                lines.push((
                    format!("{}: {}", source_text(&unresolved.source), unresolved.reason),
                    TextStyle::Danger,
                ));
            }
        }
        Self {
            lines,
            comparison: compare(project),
            chosen: None,
            open: true,
        }
    }

    fn dialog(&self) -> DialogDef {
        let mut dialog = DialogDef::new(t("tables.title"))
            .width(640.0)
            .submit_label(t("tables.close"))
            .cancel_label(t("tables.close"));
        for (text, style) in &self.lines {
            dialog = dialog.with_control(DialogControl::StyledText {
                text: text.clone(),
                style: *style,
                align_h: None,
            });
        }
        dialog = dialog.with_control(DialogControl::StyledText {
            text: t("tables.library").to_string(),
            style: TextStyle::Heading,
            align_h: None,
        });
        let (text, style) = match &self.comparison {
            Comparison::NoTable => (t("tables.cmp_no_table"), TextStyle::Muted),
            Comparison::NotFromLibrary => (t("tables.cmp_not_library"), TextStyle::Muted),
            Comparison::NoLibrary => (t("tables.cmp_no_library"), TextStyle::Muted),
            Comparison::SourceMissing => (t("tables.cmp_source_missing"), TextStyle::Warning),
            Comparison::Same => (t("tables.cmp_same"), TextStyle::Success),
            Comparison::Different(_) => (t("tables.cmp_different"), TextStyle::Warning),
        };
        dialog = dialog.with_control(DialogControl::StyledText {
            text: text.to_string(),
            style,
            align_h: None,
        });
        if let Comparison::Different(changes) = &self.comparison {
            let mut text = changes
                .iter()
                .take(30)
                .cloned()
                .collect::<Vec<_>>()
                .join("\n");
            if changes.len() > 30 {
                text.push_str(&format!(
                    "\n{}",
                    tf("tables.more", &[("count", &(changes.len() - 30))])
                ));
            }
            dialog = dialog
                .with_control(DialogControl::InfoText {
                    text,
                    align_h: None,
                })
                .with_row(ocs_plugin_api::dialog::DialogRow::new(vec![
                    DialogControl::Button {
                        id: "update".to_string(),
                        label: t("tables.update").to_string(),
                        action: None,
                        align_h: None,
                        width: None,
                    },
                    DialogControl::Button {
                        id: "keep".to_string(),
                        label: t("tables.keep").to_string(),
                        action: None,
                        align_h: None,
                        width: None,
                    },
                ]));
        }
        dialog
    }
}

impl InteractiveCommand for TablesCommand {
    fn prompt(&self) -> String {
        t("tables.title").to_string()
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
        self.chosen = match event.control_id.as_str() {
            "update" => Some("SPRI_TABLES_UPDATE_APPLY"),
            "keep" => Some("SPRI_TABLES_KEEP"),
            _ => return DialogActionResponse::None,
        };
        DialogActionResponse::Submit
    }

    fn on_dialog_response(&mut self, _response: DialogResponse) -> CommandStep {
        self.open = false;
        match self.chosen.take() {
            Some(command) => crate::command_line::dispatch(command),
            None => CommandStep::Done,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_lists_the_project_tables_and_needs_no_library() {
        let mut project = Project::new();
        project.tables = spri_catalog::project_tables::native_default_tables();
        let command = TablesCommand::new(&project);
        let dialog = command.modal_dialog().expect("dialog");
        let text = format!("{dialog:?}");
        assert!(text.contains(t("tables.equivalent")), "{text}");
        assert!(!matches!(command.comparison, Comparison::Different(_)));
        assert!(
            !text.contains("\"update\""),
            "no update button without differences"
        );
    }

    #[test]
    fn a_button_closes_the_window_and_runs_its_command() {
        let mut command = TablesCommand {
            lines: Vec::new(),
            comparison: Comparison::Different(vec!["x".into()]),
            chosen: None,
            open: true,
        };
        let event = DialogEvent {
            control_id: "keep".to_string(),
            action: "click".to_string(),
            value: None,
            current_values: Default::default(),
        };
        assert_eq!(
            command.on_dialog_action(event),
            DialogActionResponse::Submit
        );
        match command.on_dialog_response(DialogResponse::Submitted(Default::default())) {
            CommandStep::Dispatch(line) => assert_eq!(line, "SPRI_TABLES_KEEP"),
            other => panic!("{other:?}"),
        }
    }
}
