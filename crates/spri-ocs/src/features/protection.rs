//! Ceiling/rack protection matrix (`SPRI_PROTECTION`).
//!
//! The project dialog's `DeckenRegalSchutz` block is a **9-row × 5-column**
//! table: one ceiling-protection column
//! (`Deckenschutz`, P0) and four rack-protection columns
//! (`Regalschutz a…d`, P1). Each column is stored on one
//! [`spri_model::DesignArea`] ([`DesignArea::column`]) so the calculation's
//! per-area run uses that area's density and area, and the check
//! reads the same numbers.
//!
//! Rows (dialog order, units):
//!
//! 1. storage height `m`, 2. minimum application rate `mm/min`,
//! 3. actual design area `m²`, 4. max protected area/sprinkler `m²`,
//! 5. sprinkler count, 6. additional sprinklers, 7. hydraulically considered
//!    sprinklers, 8. protected levels, 9. greatest sprinkler distance `m`.
//!
//! Ceiling protection is the P0 column: an empty ceiling column is not
//! created, but a ceiling row entered without an existing ceiling area creates
//! that design area. The four rack columns behave the same (P1).

use crate::i18n::{t, tf};
use crate::units::{unit_label, Quantity};
use std::sync::Mutex;

use ocs_plugin_api::dialog::{
    DialogControl, DialogDef, DialogResponse, DialogRow, DialogValue, TextStyle,
};
use ocs_plugin_api::host::{CommandStep, HostApi, InteractiveCommand};
use spri_model::{DesignArea, DesignAreaId, Project, ProtectionColumn};

use crate::features::{Feature, Group, Tool};
use crate::persist;
use crate::setup::current_state;

/// Feature registration.
pub static FEATURE: Feature = Feature {
    name: "protection",
    commands: &["SPRI_PROTECTION", "SPRI_PROTECTION_APPLY"],
    dispatch,
    tools: &[Tool {
        group: Group::Project,
        command: "SPRI_PROTECTION",
        label: "ribbon.protection",
        icon: include_bytes!("../../icons/project.svg"),
        large: false,
    }],
};

/// Row label catalog keys; index = matrix row 0…8.
pub(crate) const ROW_LABELS: [&str; 9] = [
    "prot.row.0",
    "prot.row.1",
    "prot.row.2",
    "prot.row.3",
    "prot.row.4",
    "prot.row.5",
    "prot.row.6",
    "prot.row.7",
    "prot.row.8",
];

/// Physical quantity of each matrix row (`None` for counts), for the display
/// units: storage height, minimum application rate, design area, max protected
/// area per sprinkler, counts, greatest sprinkler distance.
const ROW_QUANTITY: [Option<Quantity>; 9] = [
    Some(Quantity::Length),
    Some(Quantity::Density),
    Some(Quantity::Area),
    Some(Quantity::Area),
    None,
    None,
    None,
    None,
    Some(Quantity::Length),
];

/// The label of matrix `row` with its unit in the display units.
fn row_label(row: usize) -> String {
    match ROW_QUANTITY[row] {
        Some(quantity) => unit_label(ROW_LABELS[row], crate::units::current(), quantity),
        None => t(ROW_LABELS[row]).to_string(),
    }
}

// Submitted matrix rows, kept between the dialog and the `_APPLY` command
// (the host calls `_APPLY` through a command string, which cannot carry a
// 9×6 table).
thread_local! {
    // Per thread: the plugin runs on one thread; parallel tests must not share it.
    static PENDING_CELL: &'static Mutex<Option<Vec<Vec<String>>>> = Box::leak(Box::new(Mutex::new(None)));
}

#[allow(non_snake_case)]
fn PENDING() -> &'static Mutex<Option<Vec<Vec<String>>>> {
    PENDING_CELL.with(|cell| *cell)
}

/// Errors of the matrix dialog.
#[derive(Debug, thiserror::Error)]
pub(crate) enum MatrixError {
    #[error("persistence: {0}")]
    Persist(#[from] crate::persist::PersistError),
    #[error("{}", crate::i18n::tf("prot.matrix_has_row_s_9", &[("v0", &.0)]))]
    WrongRowCount(usize),
    #[error("{}", crate::i18n::tf("prot.matrix_row_column_is_not", &[("row", &.row), ("column", &.column), ("value", &format!("{:?}", .value))]))]
    NotANumber {
        row: usize,
        column: usize,
        value: String,
    },
    #[error("{0}")]
    BadValue(String),
}

/// Dispatch this feature's commands.
fn dispatch(host: &mut dyn HostApi, cmd: &str) -> bool {
    let mut parts = cmd.split_whitespace();
    match parts.next() {
        Some("SPRI_PROTECTION") => {
            start(host);
            true
        }
        Some("SPRI_PROTECTION_APPLY") => {
            if let Err(error) = apply_pending(host) {
                host.push_error(&format!("SPRI_PROTECTION: {error}"));
            }
            true
        }
        _ => false,
    }
}

/// `SPRI_PROTECTION`: open the 9×5 matrix dialog.
fn start(host: &mut dyn HostApi) {
    let project = match persist::load_project(host) {
        Ok(Some(project)) => project,
        Ok(None) => {
            let (header, _) = current_state();
            let mut project = Project::new();
            project.header = header;
            project
        }
        Err(error) => {
            host.push_error(&format!("SPRI_PROTECTION: {error}"));
            return;
        }
    };
    crate::interactive::start(
        host,
        Box::new(MatrixCommand {
            rows: matrix_rows(&project),
            dialog_pending: true,
        }),
    );
}

/// Applies the table captured by the dialog.
fn apply_pending(host: &mut dyn HostApi) -> Result<(), MatrixError> {
    let rows = PENDING()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .take()
        .ok_or_else(|| MatrixError::BadValue(t("prot.no_matrix_was_submitted").to_string()))?;
    let mut project = persist::load_project(host)?.unwrap_or_else(Project::new);
    let updated = apply_matrix(&mut project, &rows)?;
    persist::save_project(host, &project)?;
    host.push_info(&tf(
        "prot.ceiling_rack_matrix_stored_on",
        &[("updated", &updated)],
    ));
    crate::calc::refresh_panel_from_record(host);
    Ok(())
}

/// The 9-row × 5-column table as dialog rows: label column + one column per
/// protection column (blank when that column has no design area).
pub(crate) fn matrix_rows(project: &Project) -> Vec<Vec<String>> {
    let units = crate::units::current();
    let mut table = Vec::with_capacity(9);
    for (row, quantity) in ROW_QUANTITY.iter().enumerate() {
        let mut cells = vec![row_label(row)];
        for column in ProtectionColumn::ALL {
            let area = project
                .design_areas
                .iter()
                .find(|area| area.column == column);
            cells.push(match area {
                Some(area) => {
                    let value = area.protection_rows()[row];
                    match quantity {
                        Some(quantity) => units.format_value(*quantity, value, 2),
                        None => format!("{value:.0}"),
                    }
                }
                None => String::new(),
            });
        }
        table.push(cells);
    }
    table
}

/// Writes a submitted table onto `project`; returns how many design areas
/// were updated or created.
pub(crate) fn apply_matrix(
    project: &mut Project,
    rows: &[Vec<String>],
) -> Result<usize, MatrixError> {
    if rows.len() != 9 {
        return Err(MatrixError::WrongRowCount(rows.len()));
    }
    let units = crate::units::current();
    let mut updated = 0usize;
    for column in ProtectionColumn::ALL {
        let index = column.index() + 1;
        let cells: Vec<&str> = rows
            .iter()
            .map(|row| row.get(index).map(String::as_str).unwrap_or_default())
            .collect();
        if cells.iter().all(|cell| cell.trim().is_empty()) {
            continue;
        }
        let mut values = [0.0_f64; 9];
        for (row, cell) in cells.iter().enumerate() {
            let text = cell.trim();
            if text.is_empty() {
                values[row] = 0.0;
                continue;
            }
            let typed = crate::units::parse_number(text).ok_or(MatrixError::NotANumber {
                row,
                column: column.index(),
                value: text.to_string(),
            })?;
            values[row] = match ROW_QUANTITY[row] {
                Some(quantity) => units.from_display(quantity, typed),
                None => typed,
            };
        }
        let position = project
            .design_areas
            .iter()
            .position(|area| area.column == column);
        let area_index = match position {
            Some(index) => index,
            None => {
                let number = unique_number(project, column.default_number());
                let mut area = DesignArea::new(DesignAreaId::new(), number, values[1], values[2]);
                area.column = column;
                project.design_areas.push(area);
                project.design_areas.len() - 1
            }
        };
        let area = &mut project.design_areas[area_index];
        for (row, value) in values.into_iter().enumerate() {
            area.set_protection_row(row, value).map_err(|message| {
                MatrixError::BadValue(tf(
                    "prot.text",
                    &[("value", &row_label(row)), ("message", &message)],
                ))
            })?;
        }
        updated += 1;
    }
    Ok(updated)
}

/// `base`, then `base (2)`, `base (3)`, … until unique.
fn unique_number(project: &Project, base: &str) -> String {
    let exists = |candidate: &str| {
        project
            .design_areas
            .iter()
            .any(|area| area.number.trim().eq_ignore_ascii_case(candidate))
    };
    if !exists(base) {
        return base.to_string();
    }
    for suffix in 2.. {
        let candidate = tf("prot.text_2", &[("base", &base), ("suffix", &suffix)]);
        if !exists(&candidate) {
            return candidate;
        }
    }
    base.to_string()
}

/// Id of the matrix cell in parameter row `row`, column `column` (0 = ceiling).
fn cell_id(row: usize, column: usize) -> String {
    format!("m_{row}_{column}")
}

/// One parameter: its full name on its own line, then one field per column labelled with the
/// column (ceiling, rack 1…4). Fields instead of a table, so the long parameter names are not
/// cut off, and every row of fields lines up.
fn matrix_rows_of(row: usize, cells: &[String], columns: &[String]) -> [DialogRow; 2] {
    let label = DialogRow::single(DialogControl::StyledText {
        text: cells.first().cloned().unwrap_or_default(),
        style: TextStyle::Strong,
        align_h: None,
    });
    let fields = DialogRow::new(
        cells
            .iter()
            .skip(1)
            .enumerate()
            .map(|(column, value)| DialogControl::Text {
                id: cell_id(row, column),
                label: columns.get(column).cloned().unwrap_or_default(),
                default: value.clone(),
            })
            .collect(),
    );
    [label, fields]
}

/// The matrix rows (label + one cell per column) from the submitted grid fields.
fn rows_from_cells(
    values: &std::collections::HashMap<String, DialogValue>,
    shown: &[Vec<String>],
) -> Vec<Vec<String>> {
    shown
        .iter()
        .enumerate()
        .map(|(row, cells)| {
            let mut out = vec![cells.first().cloned().unwrap_or_default()];
            for column in 0..cells.len().saturating_sub(1) {
                out.push(match values.get(&cell_id(row, column)) {
                    Some(DialogValue::Text(text)) => text.clone(),
                    _ => cells[column + 1].clone(),
                });
            }
            out
        })
        .collect()
}

/// Interactive matrix dialog.
struct MatrixCommand {
    rows: Vec<Vec<String>>,
    dialog_pending: bool,
}

impl InteractiveCommand for MatrixCommand {
    fn prompt(&self) -> String {
        t("prot.edit_the_ceiling_rack_protection").to_string()
    }

    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }

    fn on_enter(&mut self) -> CommandStep {
        CommandStep::Cancel
    }

    fn modal_dialog(&self) -> Option<DialogDef> {
        if !self.dialog_pending {
            return None;
        }
        let mut headers = vec![t("prot.row_label").to_string()];
        headers.extend(ProtectionColumn::ALL.iter().map(|column| match column {
            ProtectionColumn::Ceiling => t("prot.ceiling").to_string(),
            ProtectionColumn::Rack1 => t("prot.rack_1").to_string(),
            ProtectionColumn::Rack2 => t("prot.rack_2").to_string(),
            ProtectionColumn::Rack3 => t("prot.rack_3").to_string(),
            ProtectionColumn::Rack4 => t("prot.rack_4").to_string(),
        }));
        let mut dialog = {
            DialogDef::new(t("prot.ceiling_rack_protection_matrix"))
                .width(900.0)
                .submit_label(t("common.apply"))
                .cancel_label(t("common.cancel"))
                .with_control(DialogControl::InfoText {
                    text: t("prot.one_column_per_design_area").to_string(),
                    align_h: None,
                })
        };
        let columns = &headers[1..];
        for (row, cells) in self.rows.iter().enumerate() {
            for line in matrix_rows_of(row, cells, columns) {
                dialog = dialog.with_row(line);
            }
        }
        Some(dialog)
    }

    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        self.dialog_pending = false;
        match response {
            DialogResponse::Cancelled => CommandStep::Cancel,
            DialogResponse::Submitted(values) => {
                let rows = match values.get("matrix") {
                    Some(DialogValue::Table(rows)) => rows.clone(),
                    _ => rows_from_cells(&values, &self.rows),
                };
                *PENDING()
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(rows);
                crate::command_line::dispatch("SPRI_PROTECTION_APPLY")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project_with_ceiling() -> Project {
        let mut project = Project::new();
        let mut area = DesignArea::new(DesignAreaId::new(), "Deckenschutz", 5.0, 144.0);
        area.column = ProtectionColumn::Ceiling;
        area.storage_height_m = 3.5;
        project.design_areas.push(area);
        project
    }

    #[test]
    fn legacy_design_area_is_the_ceiling_column_in_a_nine_by_five_matrix() {
        // Nine parameters × (ceiling + four racks). A
        // design area from before the matrix shape defaulted to ceiling.
        let mut project = Project::new();
        project
            .design_areas
            .push(DesignArea::new(DesignAreaId::new(), "1", 5.0, 144.0));
        assert_eq!(project.design_areas[0].column, ProtectionColumn::Ceiling);
        let rows = matrix_rows(&project);
        assert_eq!(rows.len(), 9);
        assert_eq!(rows[0].len(), 1 + ProtectionColumn::ALL.len());
        assert_eq!(rows[2][1], "144.00");
        assert!(rows[0][2..].iter().all(String::is_empty));
    }

    #[test]
    fn matrix_shows_the_stored_ceiling_column() {
        let project = project_with_ceiling();
        let rows = matrix_rows(&project);
        assert_eq!(rows.len(), 9);
        assert_eq!(rows[0].len(), 6);
        assert_eq!(rows[0][1], "3.50");
        // Rack columns are blank until a rack area exists.
        assert!(rows[0][2].is_empty());
    }

    #[test]
    fn apply_creates_and_updates_columns() {
        let mut project = project_with_ceiling();
        let mut rows = matrix_rows(&project);
        rows[0][1] = "4.00".to_string();
        rows[1][1] = "7.50".to_string();
        rows[4][1] = "12".to_string();
        // Rack 1 column: fill all nine rows with values.
        for (row, value) in ["2.0", "10.0", "260", "9", "24", "4", "24", "2", "3.5"]
            .iter()
            .enumerate()
        {
            rows[row][2] = (*value).to_string();
        }
        let updated = apply_matrix(&mut project, &rows).expect("apply");
        assert_eq!(updated, 2);
        let ceiling = project
            .design_areas
            .iter()
            .find(|area| area.column == ProtectionColumn::Ceiling)
            .expect("ceiling");
        assert_eq!(ceiling.storage_height_m, 4.0);
        assert_eq!(ceiling.target_density_mm_min, 7.5);
        assert_eq!(ceiling.sprinkler_count, 12);
        let rack = project
            .design_areas
            .iter()
            .find(|area| area.column == ProtectionColumn::Rack1)
            .expect("rack 1");
        assert_eq!(rack.number, "Regalschutz 1");
        assert_eq!(rack.target_density_mm_min, 10.0);
        assert_eq!(rack.area_m2, 260.0);
        assert_eq!(rack.hydraulic_sprinkler_count, 24);
    }

    #[test]
    fn blank_rack_columns_are_not_created() {
        let mut project = project_with_ceiling();
        let rows = matrix_rows(&project);
        apply_matrix(&mut project, &rows).expect("apply");
        assert_eq!(project.design_areas.len(), 1);
    }

    #[test]
    fn bad_cells_are_rejected() {
        let mut project = project_with_ceiling();
        let mut rows = matrix_rows(&project);
        rows[0][1] = "not a number".to_string();
        let error = apply_matrix(&mut project, &rows).expect_err("bad cell");
        assert!(matches!(error, MatrixError::NotANumber { row: 0, .. }));
    }

    #[test]
    fn the_matrix_is_a_grid_of_fields_with_full_row_labels() {
        let project = project_with_ceiling();
        let rows = matrix_rows(&project);
        let command = MatrixCommand {
            rows: rows.clone(),
            dialog_pending: true,
        };
        let dialog = command.modal_dialog().expect("dialog");
        let text = format!("{dialog:?}");
        assert!(text.contains("m_0_0") && text.contains("3.50"), "{text}");
        assert!(
            !text.contains("Table {"),
            "no table that cuts the labels off"
        );
        let mut values = std::collections::HashMap::new();
        values.insert(cell_id(0, 0), DialogValue::Text("4.25".to_string()));
        let submitted = rows_from_cells(&values, &rows);
        assert_eq!(submitted[0][0], rows[0][0], "the label stays");
        assert_eq!(submitted[0][1], "4.25");
        assert_eq!(submitted[1], rows[1], "untouched cells keep their values");
    }
}
