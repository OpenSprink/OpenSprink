//! Results export formats: PDF, Excel (`.xlsx`), CSV and HTML.
//!
//! All writers are pure functions over [`Project`] and [`ReportMeta`]; they
//! return the finished file bytes so they can be unit-tested without a host or
//! a file system. [`write`] is the dispatcher used by the results window.
//!
//! PDF is produced with `printpdf` (pure Rust, built-in Helvetica) on A4
//! portrait. Tables break across pages and repeat their header row. XLSX is
//! produced with `rust_xlsxwriter` with one sheet for the summary and one per
//! result table. CSV is a single UTF-8 (BOM) semicolon-separated file with the
//! three table sections. HTML reuses the printable report from
//! [`crate::calc::export`].

use crate::calc::report_doc::{Block, State};
use crate::i18n::{t, tf};
use crate::units::{unit_label, Quantity, Units};
use std::fmt::Write as _;

use rust_xlsxwriter::{Format, Workbook, XlsxError};
#[cfg(test)]
use spri_catalog::default_equivalent_table;
use spri_model::{DesignArea, NodeId, Project};

use crate::calc::emitters::is_sprinkler;
use crate::calc::export::{fitting_code, fittings_text, render_html, ReportMeta, PROGRAM_NAME};
use crate::calc::report_pages::{is_pump_pressure, vorgabe_label};

/// UTF-8 byte-order mark so spreadsheet programs detect the encoding.
const BOM: &str = "\u{feff}";

/// Export file formats offered by the results window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportFormat {
    /// Printable A4 PDF.
    Pdf,
    /// Excel workbook, one sheet per table plus the summary.
    Xlsx,
    /// Semicolon-separated CSV with the three result tables.
    Csv,
    /// Self-contained HTML report (same as `SPRI_REPORT`).
    Html,
}

impl ExportFormat {
    /// Every format in the order offered by the export dialog.
    pub const ALL: [ExportFormat; 4] = [
        ExportFormat::Pdf,
        ExportFormat::Xlsx,
        ExportFormat::Csv,
        ExportFormat::Html,
    ];

    /// File extension without the dot.
    pub fn extension(self) -> &'static str {
        match self {
            ExportFormat::Pdf => "pdf",
            ExportFormat::Xlsx => "xlsx",
            ExportFormat::Csv => "csv",
            ExportFormat::Html => "html",
        }
    }

    /// Short label for a choice control.
    pub fn label(self) -> &'static str {
        match self {
            ExportFormat::Pdf => "PDF (.pdf)",
            ExportFormat::Xlsx => "Excel (.xlsx)",
            ExportFormat::Csv => "CSV (.csv)",
            ExportFormat::Html => "HTML (.html)",
        }
    }

    /// Map a choice-control index back to a format (unknown = PDF).
    pub fn from_choice_index(index: usize) -> Self {
        Self::ALL.get(index).copied().unwrap_or(ExportFormat::Pdf)
    }

    /// Choice labels for a dialog.
    pub fn choice_labels() -> Vec<String> {
        Self::ALL
            .iter()
            .map(|format| format.label().to_string())
            .collect()
    }
}

/// Errors raised while rendering an export format.
#[derive(Debug, thiserror::Error)]
pub enum ExportFormatError {
    /// The PDF writer failed.
    #[error("{}", crate::i18n::tf("fmt.pdf_export_failed", &[("v0", &.0)]))]
    Pdf(String),
    /// The workbook writer failed.
    #[error("{}", crate::i18n::tf("fmt.excel_export_failed", &[("v0", &.0)]))]
    Xlsx(#[from] XlsxError),
}

/// One report table: a title, a header row and data rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReportTable {
    /// Human title shown above the table.
    pub title: String,
    /// Column headers.
    pub headers: Vec<String>,
    /// Data rows, one entry per column.
    pub rows: Vec<Vec<String>>,
    /// Percentage tint per cell (0–100 % of the column's largest value), parallel to `rows`;
    /// empty = no tints (the PDF draws them, the text formats ignore them).
    pub tints: Vec<Vec<Option<u8>>>,
}

/// The three result tables in report order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReportTables {
    /// Pipe table (Rohrleitungen).
    pub pipes: ReportTable,
    /// Sprinkler table (Sprinkler).
    pub sprinklers: ReportTable,
    /// Node table (Knoten).
    pub nodes: ReportTable,
}

impl ReportTables {
    /// All tables in report order.
    pub fn all(&self) -> [&ReportTable; 3] {
        [&self.pipes, &self.sprinklers, &self.nodes]
    }
}

/// Render `format` for `project` and return the complete file bytes.
pub fn write(
    format: ExportFormat,
    project: &Project,
    meta: &ReportMeta,
) -> Result<Vec<u8>, ExportFormatError> {
    match format {
        ExportFormat::Pdf => pdf_bytes(project, meta),
        ExportFormat::Xlsx => xlsx_bytes(project, meta),
        ExportFormat::Csv => Ok(csv_bytes(project)),
        ExportFormat::Html => Ok(html_bytes(project, meta)),
    }
}

/// Printable A4 PDF of the results.
///
/// The PDF walks the same [`crate::calc::report_pages::page_plan`] as the HTML
/// report (C1): cover, 30-row pressure-loss pages, optional lists, diagram.
pub fn pdf_bytes(project: &Project, meta: &ReportMeta) -> Result<Vec<u8>, ExportFormatError> {
    let layout = if crate::calc::report_pages::ReportOptions::from_project(project)
        .display()
        .compact_layout()
    {
        crate::calc::report_pdf::Layout::Compact
    } else {
        crate::calc::report_pdf::Layout::Classic
    };
    crate::calc::report_pdf::render(project, meta, layout)
}

/// Excel workbook with a Summary sheet and one sheet per result table.
pub fn xlsx_bytes(project: &Project, meta: &ReportMeta) -> Result<Vec<u8>, ExportFormatError> {
    use crate::calc::report_pages::{
        page_plan, page_title, DiagramLabels, PageKind, ReportOptions,
    };
    use rust_xlsxwriter::{Color, FormatBorder};

    // One sheet per page of the report's page plan, with the report's own
    // blocks and tables: the workbook reads like the HTML/PDF.
    let mut workbook = Workbook::new();
    let styles = XlsxStyles {
        bold: Format::new().set_bold(),
        title: Format::new().set_bold().set_font_size(16),
        heading: Format::new()
            .set_bold()
            .set_font_size(12)
            .set_border_bottom(FormatBorder::Thin),
        header: Format::new()
            .set_bold()
            .set_background_color(Color::RGB(0xEEEEEE))
            .set_border_bottom(FormatBorder::Thin),
        ok: Format::new()
            .set_bold()
            .set_font_color(Color::RGB(0x1A7F37)),
        bad: Format::new()
            .set_bold()
            .set_font_color(Color::RGB(0xB42318)),
        note: Format::new()
            .set_italic()
            .set_font_color(Color::RGB(0x555555)),
    };
    let tables = report_tables(project);
    let options = ReportOptions::from_project(project);
    let plan = page_plan(project, &options, tables.pipes.rows.len());
    let mut seen = std::collections::HashSet::new();
    for page in &plan {
        // The pressure-loss table spans several printed pages; one sheet.
        if !seen.insert(std::mem::discriminant(&page.kind)) {
            continue;
        }
        let sheet = workbook.add_worksheet();
        sheet.set_name(sheet_name(page_title(page.kind)))?;
        match page.kind {
            PageKind::Cover => {
                xlsx_blocks(
                    sheet,
                    &styles,
                    &crate::calc::export::cover_blocks(project, meta),
                    0,
                )?;
                sheet.set_column_width(0, 40)?;
                sheet.set_column_width(1, 36)?;
                sheet.set_column_width(2, 14)?;
            }
            PageKind::Table { .. } => {
                let end = xlsx_table(sheet, &styles, &tables.pipes.headers, &tables.pipes.rows, 0)?;
                sheet.set_freeze_panes(1, 0)?;
                // The detail sections follow the pressure-loss table, as in
                // the HTML report and the PDF.
                xlsx_blocks(
                    sheet,
                    &styles,
                    &crate::calc::export::detail_blocks(project),
                    end + 2,
                )?;
                sheet.autofit();
            }
            PageKind::EquivalentLengths
            | PageKind::Fittings
            | PageKind::PipeLengths
            | PageKind::PipeList => {
                let table = match page.kind {
                    PageKind::EquivalentLengths => equivalent_length_table(project),
                    PageKind::Fittings => fitting_table(project),
                    PageKind::PipeLengths => pipe_lengths_table(project),
                    _ => pipe_list_table(project),
                };
                xlsx_table(sheet, &styles, &table.headers, &table.rows, 0)?;
                sheet.set_freeze_panes(1, 0)?;
                sheet.autofit();
            }
            PageKind::Diagram => {
                let units = crate::units::current();
                let labels = DiagramLabels::from_project(project, meta);
                let mut blocks = vec![Block::Figures(
                    labels
                        .rows(units)
                        .into_iter()
                        .map(|row| {
                            crate::calc::report_doc::Figure::new(row.label, row.value, row.unit)
                        })
                        .collect(),
                )];
                blocks.push(Block::Plain(
                    labels
                        .footer(units)
                        .iter()
                        .map(|(label, value)| (label.to_string(), value.clone()))
                        .collect(),
                ));
                let end = xlsx_blocks(sheet, &styles, &blocks, 0)?;
                // The curve data behind the chart, in display units.
                let chart = crate::calc::export::curve_chart(project, meta, units);
                let mut rows = Vec::new();
                for series in &chart.series {
                    for &(flow, pressure) in &series.points {
                        rows.push(vec![
                            series.name.clone(),
                            units.format_value(Quantity::Flow, flow, 1),
                            units.format_value(Quantity::Pressure, pressure, 3),
                        ]);
                    }
                }
                for (caption, points) in [
                    (t("exp.diagram.p_hydr"), &chart.required),
                    (t("exp.diagram.p_nenn"), &chart.operating),
                ] {
                    for point in points {
                        rows.push(vec![
                            caption.to_string(),
                            units.format_value(Quantity::Flow, point.flow_l_min, 1),
                            units.format_value(Quantity::Pressure, point.pressure_bar, 3),
                        ]);
                    }
                }
                let headers = vec![
                    t("exp.col.kind").to_string(),
                    unit_label("exp.th.flow", units, Quantity::Flow),
                    unit_label("exp.th.pressure", units, Quantity::Pressure),
                ];
                xlsx_table(sheet, &styles, &headers, &rows, end + 1)?;
                sheet.set_column_width(0, 36)?;
                sheet.set_column_width(1, 24)?;
                sheet.set_column_width(2, 18)?;
            }
        }
    }
    Ok(workbook.save_to_buffer()?)
}

/// Cell formats of the workbook.
struct XlsxStyles {
    bold: Format,
    title: Format,
    heading: Format,
    header: Format,
    ok: Format,
    bad: Format,
    note: Format,
}

/// A valid worksheet name (≤ 31 characters, none of `[]:*?/\`).
fn sheet_name(title: &str) -> String {
    title
        .chars()
        .map(|c| if "[]:*?/\\".contains(c) { '-' } else { c })
        .take(31)
        .collect()
}

fn xlsx_cell(row: usize, column: usize) -> Result<(u32, u16), ExportFormatError> {
    let row = u32::try_from(row).map_err(|_| XlsxError::ParameterError("too many rows".into()))?;
    let column =
        u16::try_from(column).map_err(|_| XlsxError::ParameterError("too many columns".into()))?;
    Ok((row, column))
}

/// A table with a bold header row at `start`; returns the next free row.
fn xlsx_table(
    sheet: &mut rust_xlsxwriter::Worksheet,
    styles: &XlsxStyles,
    headers: &[String],
    rows: &[Vec<String>],
    start: usize,
) -> Result<usize, ExportFormatError> {
    for (column, header) in headers.iter().enumerate() {
        let (row, column) = xlsx_cell(start, column)?;
        sheet.write_string_with_format(row, column, header, &styles.header)?;
    }
    for (index, values) in rows.iter().enumerate() {
        for (column, value) in values.iter().enumerate() {
            let (row, column) = xlsx_cell(start + 1 + index, column)?;
            sheet.write_string(row, column, value)?;
        }
    }
    Ok(start + 1 + rows.len())
}

/// Report blocks from row `start`, the same order as the HTML/PDF; returns
/// the next free row.
fn xlsx_blocks(
    sheet: &mut rust_xlsxwriter::Worksheet,
    styles: &XlsxStyles,
    blocks: &[Block],
    start: usize,
) -> Result<usize, ExportFormatError> {
    let mut row = start;
    let text = |sheet: &mut rust_xlsxwriter::Worksheet,
                row: usize,
                column: usize,
                value: &str,
                format: Option<&Format>|
     -> Result<(), ExportFormatError> {
        let (r, c) = xlsx_cell(row, column)?;
        match format {
            Some(format) => sheet.write_string_with_format(r, c, value, format)?,
            None => sheet.write_string(r, c, value)?,
        };
        Ok(())
    };
    for block in blocks {
        match block {
            Block::CoverHead(head) => {
                text(sheet, row, 0, &head.title, Some(&styles.title))?;
                text(sheet, row + 1, 0, &head.subtitle, Some(&styles.note))?;
                row += 3;
                for (column, (heading, lines)) in head.addresses.iter().enumerate() {
                    text(sheet, row, column, heading, Some(&styles.bold))?;
                    for (offset, line) in lines.iter().enumerate() {
                        text(sheet, row + 1 + offset, column, line, None)?;
                    }
                }
                row += 2 + head
                    .addresses
                    .iter()
                    .map(|(_, lines)| lines.len())
                    .max()
                    .unwrap_or(0);
                for spans in &head.checks {
                    text(sheet, row, 0, &spans.join("   "), None)?;
                    row += 1;
                }
                row += 1;
                for figure in &head.fields {
                    text(sheet, row, 0, &figure.label, Some(&styles.bold))?;
                    text(sheet, row, 1, &figure.value_with_unit(), None)?;
                    row += 1;
                }
                for (label, value) in &head.meta {
                    text(sheet, row, 0, label, Some(&styles.bold))?;
                    text(sheet, row, 1, value, None)?;
                    row += 1;
                }
                row += 1;
            }
            Block::Heading(heading) => {
                row += 1;
                text(sheet, row, 0, heading, Some(&styles.heading))?;
                row += 1;
            }
            Block::Figures(figures) => {
                for figure in figures {
                    text(sheet, row, 0, &figure.label, Some(&styles.bold))?;
                    text(sheet, row, 1, &figure.value, None)?;
                    text(sheet, row, 2, &figure.unit, None)?;
                    row += 1;
                }
            }
            Block::Plain(rows) => {
                for (label, value) in rows {
                    text(sheet, row, 0, label, Some(&styles.bold))?;
                    text(sheet, row, 1, value, None)?;
                    row += 1;
                }
            }
            Block::Note(note) | Block::Text(note) => {
                text(sheet, row, 0, note, Some(&styles.note))?;
                row += 1;
            }
            Block::Verdict {
                state,
                text: verdict,
            } => {
                let format = match state {
                    State::Ok => &styles.ok,
                    State::Bad => &styles.bad,
                    State::Unknown => &styles.bold,
                };
                text(sheet, row, 0, verdict, Some(format))?;
                row += 1;
            }
            Block::Table(table) => {
                let rows: Vec<Vec<String>> = table
                    .rows
                    .iter()
                    .map(|row| row.cells.iter().map(|cell| cell.joined()).collect())
                    .collect();
                row = xlsx_table(sheet, styles, &table.headers, &rows, row)?;
            }
        }
    }
    Ok(row)
}

/// Combined semicolon-separated CSV (BOM, one section per table).
pub fn csv_bytes(project: &Project) -> Vec<u8> {
    csv_text(project).into_bytes()
}

/// Combined semicolon-separated CSV as text.
pub fn csv_text(project: &Project) -> String {
    let tables = report_tables(project);
    let mut out = String::from(BOM);
    for table in tables.all() {
        let _ = writeln!(out, "# {}", table.title);
        let _ = write!(out, "{}", csv_line(&table.headers));
        for row in &table.rows {
            let _ = write!(out, "{}", csv_line(row));
        }
        out.push('\n');
    }
    out
}

/// Self-contained printable HTML report.
pub fn html_bytes(project: &Project, meta: &ReportMeta) -> Vec<u8> {
    render_html(project, meta).into_bytes()
}

/// Build the pipe, sprinkler and node tables for reports and the results
/// window.
///
/// The rows are the report's own document tables:
/// [`super::export::pressure_loss_table`], [`super::export::sprinkler_table`]
/// and [`super::export::node_table`]. This function only flattens each cell to
/// its plain text, so the CSV, PDF, XLSX, dock panel and results window show
/// the HTML report's columns by construction.
pub fn report_tables(project: &Project) -> ReportTables {
    ReportTables {
        pipes: plain_report_table(
            t("fmt.pipes_rohrleitungen").to_string(),
            &super::export::pressure_loss_table(project),
        ),
        sprinklers: plain_report_table(
            t("fmt.sprinklers_sprinkler").to_string(),
            &super::export::sprinkler_table(project),
        ),
        nodes: plain_report_table(
            t("fmt.nodes_knoten").to_string(),
            &super::export::node_table(project),
        ),
    }
}

/// One report table as plain text (the PDF/XLSX/CSV/panel form of a document
/// table): headers plus each cell's `joined()` text.
fn plain_report_table(title: String, table: &super::report_doc::Table) -> ReportTable {
    ReportTable {
        title,
        headers: table.headers.clone(),
        rows: table
            .rows
            .iter()
            .map(|row| {
                row.cells
                    .iter()
                    .map(super::report_doc::Cell::joined)
                    .collect()
            })
            .collect(),
        tints: table
            .rows
            .iter()
            .map(|row| {
                row.cells
                    .iter()
                    .map(|cell| {
                        cell.share
                            .filter(|share| share.is_finite() && *share > 0.0)
                            .map(|share| (share.min(1.0) * 100.0).round() as u8)
                    })
                    .collect()
            })
            .collect(),
    }
}

/// Rows per printed pressure-loss page: strictly 30, with no
/// strand keeping across pages.
pub const PRESSURE_LOSS_PAGE_ROWS: usize = 30;

/// Pipes in report order (number, then id).
fn sorted_pipes(project: &Project) -> Vec<&spri_model::Pipe> {
    let mut pipes: Vec<_> = project.network.pipes.values().collect();
    pipes.sort_by(|left, right| {
        crate::calc::report_doc::natural_cmp(&left.number, &right.number)
            .then_with(|| left.id.cmp(&right.id))
    });
    pipes
}

/// Optional equivalent-length table (`AequiPag.FRP`, `Flag_5`).
///
/// The hydraulic length is `spri_calc::pipe_hydraulic_length` — the same
/// single source as the pressure-loss table; the equivalent length is its
/// difference from the physical pipe length.
pub fn equivalent_length_table(project: &Project) -> ReportTable {
    let units = crate::units::current();
    let options = crate::calc::calc_options_for_results(project);
    // One valve plan per render, not one per pipe.
    let hydraulic_lengths = spri_calc::pipe_hydraulic_lengths(project, &project.tables, &options);
    let rows = sorted_pipes(project)
        .into_iter()
        .map(|pipe| {
            let hydraulic = hydraulic_lengths
                .get(&pipe.id)
                .map(spri_calc::PipeHydraulicLength::hydraulic_m);
            let equivalent = hydraulic.map(|hydraulic| (hydraulic - pipe.length.m()).max(0.0));
            vec![
                pipe.number.clone(),
                fittings_text(project, pipe),
                units.format_value(Quantity::Length, pipe.length.m(), 2),
                equivalent
                    .map(|value| units.format_value(Quantity::Length, value, 2))
                    .unwrap_or_else(|| "–".to_string()),
                hydraulic
                    .map(|value| units.format_value(Quantity::Length, value, 2))
                    .unwrap_or_else(|| "–".to_string()),
            ]
        })
        .collect();
    ReportTable {
        title: t("fmt.opt.equivalent_lengths").to_string(),
        headers: vec![
            t("fmt.col.no").to_string(),
            t("fmt.col.installations").to_string(),
            unit_label("fmt.col.length_of_pipe", units, Quantity::Length),
            unit_label("fmt.col.equivalent_length", units, Quantity::Length),
            unit_label("fmt.col.hydraulic_total_length", units, Quantity::Length),
        ],
        rows,
        tints: Vec::new(),
    }
}

/// Optional fitting list (`FormList.FRP`, `Flag_8`).
///
/// One row per declared or geometry-derived fitting; the count is the stored
/// `FittingCount` (never recomputed here).
pub fn fitting_table(project: &Project) -> ReportTable {
    let mut rows = Vec::new();
    for pipe in sorted_pipes(project) {
        for fitting in &pipe.fittings {
            if fitting.count > 0 {
                rows.push(vec![
                    pipe.number.clone(),
                    fitting_code(fitting.kind).to_string(),
                    fitting.count.to_string(),
                    String::new(),
                ]);
            }
        }
        for fitting in &pipe.derived_fittings {
            if fitting.count > 0 {
                rows.push(vec![
                    pipe.number.clone(),
                    fitting_code(fitting.kind).to_string(),
                    fitting.count.to_string(),
                    t("fmt.opt.derived").to_string(),
                ]);
            }
        }
        for custom in &pipe.custom_fittings {
            if custom.count > 0 {
                rows.push(vec![
                    pipe.number.clone(),
                    custom.name.clone(),
                    custom.count.to_string(),
                    t("fmt.opt.custom").to_string(),
                ]);
            }
        }
    }
    ReportTable {
        title: t("fmt.opt.fittings").to_string(),
        headers: vec![
            t("fmt.col.no").to_string(),
            t("fmt.opt.fitting").to_string(),
            t("fmt.opt.count").to_string(),
            t("fmt.opt.source").to_string(),
        ],
        rows,
        tints: Vec::new(),
    }
}

/// Optional pipe-length table (`Rohrlängen`, `Flag_9`).
pub fn pipe_lengths_table(project: &Project) -> ReportTable {
    let units = crate::units::current();
    let rows = sorted_pipes(project)
        .into_iter()
        .map(|pipe| {
            vec![
                pipe.number.clone(),
                dn_text(units, pipe.nominal_dn),
                units.format_value(Quantity::Length, pipe.length.m(), 2),
            ]
        })
        .collect();
    ReportTable {
        title: t("fmt.opt.pipe_lengths").to_string(),
        headers: vec![
            t("fmt.col.no").to_string(),
            "DN".to_string(),
            unit_label("fmt.col.length_of_pipe", units, Quantity::Length),
        ],
        rows,
        tints: Vec::new(),
    }
}

/// Optional pipe list (`RohreList.FRP`, `Flag_10`).
pub fn pipe_list_table(project: &Project) -> ReportTable {
    let units = crate::units::current();
    let rows = sorted_pipes(project)
        .into_iter()
        .map(|pipe| {
            vec![
                pipe.number.clone(),
                dn_text(units, pipe.nominal_dn),
                units.format_value(Quantity::Length, pipe.length.m(), 2),
                pipe.material.clone().unwrap_or_default(),
                pipe.remark.clone(),
            ]
        })
        .collect();
    ReportTable {
        title: t("fmt.opt.pipe_list").to_string(),
        headers: vec![
            t("fmt.col.no").to_string(),
            "DN".to_string(),
            unit_label("fmt.col.length_of_pipe", units, Quantity::Length),
            t("fmt.opt.material").to_string(),
            t("fmt.col.remarks").to_string(),
        ],
        rows,
        tints: Vec::new(),
    }
}

/// Split table rows into printed pages of at most
/// [`PRESSURE_LOSS_PAGE_ROWS`] rows.
pub fn pressure_loss_pages(rows: &[Vec<String>]) -> Vec<&[Vec<String>]> {
    rows.chunks(PRESSURE_LOSS_PAGE_ROWS).collect()
}

/// Arrival time at the pipe's downstream end along the solved flow direction,
/// s. Blank when the pipe carries no flow
/// (`|Q| ≤ floor_m3_s`, [`crate::features::dry::flow_floor_m3_s`]) or the node
/// arrival time is unknown.
pub(crate) fn flow_time_cell(
    flow_m3_s: Option<f64>,
    floor_m3_s: f64,
    pipe: &spri_model::Pipe,
    arrival_s: &std::collections::BTreeMap<spri_model::NodeId, f64>,
) -> String {
    let downstream = match flow_m3_s {
        Some(flow) if flow > floor_m3_s => pipe.to,
        Some(flow) if flow < -floor_m3_s => pipe.from,
        _ => return "–".to_string(),
    };
    arrival_s
        .get(&downstream)
        .filter(|seconds| seconds.is_finite() && **seconds > 0.0)
        .map(|seconds| crate::units::current().format_display(*seconds, 2))
        .unwrap_or_else(|| "–".to_string())
}

/// Which block of the report summary a [`SummarySection`] holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SummaryKind {
    /// Object, project number, standard, hazard and storage, drawing, date.
    Project,
    /// Verdict, Vorgabe, available/required pressure and the totals.
    Result,
    /// Design area, counts, solver state, warnings, flow time, supply name.
    Network,
    /// The six supply-diagram figures: three pressures (feed, pump, reserve)
    /// followed by the three matching flows (see [`SummarySection::supply_grid`]).
    SupplyPoints,
    /// The nine-row block of the design area the run used.
    DesignArea,
    /// Worst sprinkler and the pressure/velocity envelope.
    Worst,
    /// Foam sizing rows.
    Foam,
    /// One duty row per pump.
    Pumps,
    /// Program name and version.
    About,
}

/// One block of the report summary.
#[derive(Debug, Clone, PartialEq)]
pub struct SummarySection {
    pub kind: SummaryKind,
    pub rows: Vec<(String, String)>,
}

impl SummarySection {
    /// `[(pressure, flow); 3]` for feed (design), pump (operating) and reserve
    /// of a [`SummaryKind::SupplyPoints`] section, in the producer's own order.
    pub fn supply_grid(&self) -> Option<[(&str, &str); 3]> {
        if self.kind != SummaryKind::SupplyPoints || self.rows.len() != 6 {
            return None;
        }
        let cell = |index: usize| -> (&str, &str) {
            (self.rows[index].1.as_str(), self.rows[index + 3].1.as_str())
        };
        Some([cell(0), cell(1), cell(2)])
    }
}

fn cut(sections: &mut Vec<SummarySection>, kind: SummaryKind, rows: &mut Vec<(String, String)>) {
    if !rows.is_empty() {
        sections.push(SummarySection {
            kind,
            rows: std::mem::take(rows),
        });
    }
}

/// Summary rows shared by the PDF and XLSX writers: [`summary_sections`] in
/// order, flattened.
pub fn summary_rows(project: &Project, meta: &ReportMeta) -> Vec<(String, String)> {
    summary_sections(project, meta)
        .into_iter()
        .flat_map(|section| section.rows)
        .collect()
}

/// The report summary in blocks; the results window renders one card per
/// block, the PDF/XLSX the flattened [`summary_rows`]. The one source of every
/// summary figure.
pub fn summary_sections(project: &Project, meta: &ReportMeta) -> Vec<SummarySection> {
    let units = crate::units::current();
    let results = project.results.as_ref();
    let mut sections = Vec::new();
    let no_intersection = meta
        .diagram
        .as_ref()
        .is_some_and(|diagram| diagram.verdict.is_no_intersection());
    let mut rows = vec![
        (
            t("fmt.project_objekt").to_string(),
            text(&project.header.object_name),
        ),
        (
            t("fmt.project_number_projekt_nr").to_string(),
            text(&project.header.project_number),
        ),
        (
            t("fmt.standard_regelwerk").to_string(),
            text(crate::features::dry::run_standard(project).label()),
        ),
        (
            t("fmt.hazard_class_brandgefahr").to_string(),
            text(&crate::features::dry::run_header(project).hazard_class),
        ),
        (
            t("fmt.storage_commodity_class").to_string(),
            text(&crate::features::dry::run_header(project).storage_class),
        ),
        (
            t("fmt.storage_type").to_string(),
            text(&crate::features::dry::run_header(project).storage_type),
        ),
        (
            t("fmt.storage_ceiling_height").to_string(),
            crate::units::shown(
                Quantity::Length,
                crate::features::dry::run_header(project).storage_ceiling_height_m,
            ),
        ),
        (
            t("fmt.storage_height").to_string(),
            crate::units::shown(
                Quantity::Length,
                crate::features::dry::run_header(project).storage_height_m,
            ),
        ),
        (
            t("fmt.drawing_zeichnung").to_string(),
            if meta.drawing_file.trim().is_empty() {
                "-".to_string()
            } else {
                meta.drawing_file.clone()
            },
        ),
        (
            t("fmt.generated_erstellt").to_string(),
            if meta.generated_at.trim().is_empty() {
                "-".to_string()
            } else {
                meta.generated_at.clone()
            },
        ),
    ];
    cut(&mut sections, SummaryKind::Project, &mut rows);
    rows.extend([
        (
            t("fmt.verdict_ergebnis").to_string(),
            crate::calc::export::supply_verdict_text(
                meta,
                crate::calc::export::VerdictStyle::Short,
            ),
        ),
        (
            t("exp.cover.vorgabe").to_string(),
            t(vorgabe_label(project, is_pump_pressure(project))).to_string(),
        ),
        (
            t("fmt.available_pressure_at_the_supply").to_string(),
            if no_intersection {
                t("exp.n_ok").to_string()
            } else {
                pressure_text(meta.available_bar)
            },
        ),
        (
            t("fmt.required_pressure_at_the_supply").to_string(),
            pressure_text(meta.required_bar),
        ),
        (
            t("fmt.total_flow_gesamtvolumenstrom").to_string(),
            results
                .map(|results| {
                    units.format(Quantity::Flow, results.summary.total_demand.l_min(), 2)
                })
                .unwrap_or_else(|| "-".to_string()),
        ),
        (
            t("fmt.total_supply_gesamtzulauf").to_string(),
            results
                .map(|results| {
                    units.format(Quantity::Flow, results.summary.total_supply.l_min(), 2)
                })
                .unwrap_or_else(|| "-".to_string()),
        ),
        (
            t("fmt.supply_flow_zulaufvolumenstrom").to_string(),
            meta.supply_flow_l_min
                .map(|flow| units.format(Quantity::Flow, flow, 2))
                .unwrap_or_else(|| "-".to_string()),
        ),
    ]);
    cut(&mut sections, SummaryKind::Result, &mut rows);
    rows.extend([
        (
            t("fmt.design_area_wirkfl_che").to_string(),
            design_area_text(project),
        ),
        (
            t("fmt.sprinklers_sprinkler_2").to_string(),
            project.network.emitters.len().to_string(),
        ),
        (
            t("fmt.pipes_rohrleitungen_2").to_string(),
            project.network.pipes.len().to_string(),
        ),
        (
            t("fmt.solver_l_ser").to_string(),
            results
                .map(|results| {
                    tf(
                        "fmt.iteration_s",
                        &[
                            (
                                "iterations",
                                &(results
                                    .summary
                                    .iterations
                                    .map(|iterations| iterations.to_string())
                                    .unwrap_or_else(|| "-".to_string())),
                            ),
                            (
                                "value",
                                &if results.summary.converged {
                                    t("fmt.converged")
                                } else {
                                    t("fmt.not_converged")
                                },
                            ),
                        ],
                    )
                })
                .unwrap_or_else(|| "-".to_string()),
        ),
        (
            t("fmt.warnings_warnungen").to_string(),
            results
                .map(|results| results.warnings.len().to_string())
                .unwrap_or_else(|| "0".to_string()),
        ),
    ]);
    // The flow time and its end node on the results cover, for every system
    // Same `SystemSummary` the report block uses.
    let system = crate::features::dry::summary(project);
    if let Some(seconds) = system.flow_time_s {
        rows.push((
            t("fmt.flow_time_fliesszeit").to_string(),
            format!("{} s", units.format_display(seconds, 1)),
        ));
    }
    if let Some(node) = system.flow_time_node {
        rows.push((
            t("fmt.flow_time_node_knotenflzeit").to_string(),
            node_text(project, node),
        ));
    }
    // A8: the supply's own name in results and report.
    if let Some(supply) = project.network.supplies.values().next() {
        let name = if supply.label.trim().is_empty() {
            supply.number.clone()
        } else {
            supply.label.clone()
        };
        rows.push((t("fmt.supply_name").to_string(), text(&name)));
    }

    cut(&mut sections, SummaryKind::Network, &mut rows);
    // B4: six supply figures from the one `SupplyDiagram` model: at the
    // feed point = design point (`P hydr`, `Q hydr`), pump = operating
    // point (`P hydr`, `Q hydr`), pump = operating point (`P nenn`, `Q nenn`),
    // reserve = their difference.
    if let Some(diagram) = meta.diagram.as_ref() {
        let supply_pressure = diagram.design.map(|(_, pressure)| pressure);
        let supply_flow = diagram.design.map(|(flow, _)| flow);
        // `n.OK`: no operating point, so the pump and reserve cells print the
        // literal `n.OK` instead of a made-up point.
        let n_ok = || t("exp.n_ok").to_string();
        let pump_pressure = (!no_intersection).then_some(diagram.operating.1);
        let pump_flow = (!no_intersection).then_some(diagram.operating.0);
        let pressure_reserve = (!no_intersection)
            .then(|| diagram.pressure_reserve_bar())
            .flatten();
        let flow_reserve = (!no_intersection)
            .then(|| diagram.flow_reserve_l_min())
            .flatten();
        for (label, value) in [
            (
                t("fmt.supply_pressure_at_the_feed"),
                pressure_text(supply_pressure),
            ),
            (
                t("fmt.pump_pressure"),
                if no_intersection {
                    n_ok()
                } else {
                    pressure_text(pump_pressure)
                },
            ),
            (
                t("fmt.pressure_reserve"),
                if no_intersection {
                    n_ok()
                } else {
                    pressure_text(pressure_reserve)
                },
            ),
            (
                t("fmt.supply_flow_at_the_feed"),
                supply_flow
                    .map(|flow| units.format(Quantity::Flow, flow, 2))
                    .unwrap_or_else(|| "-".to_string()),
            ),
            (
                t("fmt.pump_flow"),
                if no_intersection {
                    n_ok()
                } else {
                    pump_flow
                        .map(|flow| units.format(Quantity::Flow, flow, 2))
                        .unwrap_or_else(|| "-".to_string())
                },
            ),
            (
                t("fmt.flow_reserve"),
                if no_intersection {
                    n_ok()
                } else {
                    flow_reserve
                        .map(|flow| units.format(Quantity::Flow, flow, 2))
                        .unwrap_or_else(|| "-".to_string())
                },
            ),
        ] {
            rows.push((label.to_string(), value));
        }
    }

    cut(&mut sections, SummaryKind::SupplyPoints, &mut rows);
    // B6: the nine-row design-area block — the area the run used
    // not the first area in the drawing.
    if let Some(area) = crate::features::dry::design_area_of_results(project) {
        for (label, value) in [
            (
                t("fmt.da_storage_height"),
                units.format(Quantity::Length, area.storage_height_m, 2),
            ),
            (
                t("fmt.da_density"),
                units.format(Quantity::Density, area.target_density_mm_min, 2),
            ),
            (
                t("fmt.da_area"),
                units.format(Quantity::Area, area.area_m2, 2),
            ),
            (
                t("fmt.da_max_protection"),
                crate::calc::export::area_max_protection_area_m2(project, area)
                    .map(|value| units.format(Quantity::Area, value, 2))
                    .unwrap_or_else(|| "–".to_string()),
            ),
            (t("fmt.da_sprinklers"), area.sprinkler_count.to_string()),
            (
                t("fmt.da_additional"),
                area.additional_sprinkler_count.to_string(),
            ),
            (
                t("fmt.da_hydraulic"),
                area.hydraulic_sprinkler_count.to_string(),
            ),
            (t("fmt.da_floors"), area.floor_count.to_string()),
            (
                t("fmt.da_spacing"),
                units.format(Quantity::Length, area.max_spacing_m, 2),
            ),
        ] {
            rows.push((label.to_string(), value));
        }
    }

    cut(&mut sections, SummaryKind::DesignArea, &mut rows);
    // B7: worst sprinkler and the pressure/velocity envelope.
    if let Some(results) = results {
        // Ranked by pressure margin, the same as the labels/panel.
        let worst = super::labels::sprinkler_margins(project, results)
            .filter(|(id, _)| project.network.emitters.get(id).is_some_and(is_sprinkler))
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .and_then(|(id, _)| {
                Some((
                    project.network.emitters.get(&id)?,
                    results.emitter.get(&id)?,
                ))
            });
        if let Some((emitter, result)) = worst {
            let number = emitter.number.trim_start_matches(['S', 's']);
            rows.push((
                t("fmt.worst_sprinkler").to_string(),
                format!("{} / {}", node_text(project, emitter.node), number),
            ));
            rows.push((
                t("fmt.worst_min_pressure").to_string(),
                units.format(Quantity::Pressure, result.pressure.bar(), 3),
            ));
            rows.push((
                t("fmt.worst_discharge").to_string(),
                units.format(Quantity::Flow, result.flow.l_min(), 2),
            ));
            let geodetic = project
                .network
                .nodes
                .get(&emitter.node)
                .map(|node| node.elevation.m())
                .unwrap_or(0.0);
            rows.push((
                t("fmt.worst_geodetic").to_string(),
                units.format(Quantity::Length, geodetic, 2),
            ));
        }
        if let Some(envelope) = crate::calc::export::pressure_envelope(results) {
            rows.push((
                t("fmt.pressure_min_max").to_string(),
                format!(
                    "{} / {}",
                    units.format(Quantity::Pressure, envelope.min_bar, 3),
                    units.format(Quantity::Pressure, envelope.max_bar, 3)
                ),
            ));
        }
        let max_velocity = crate::calc::export::max_velocity(results);
        rows.push((
            t("fmt.max_velocity").to_string(),
            units.format(Quantity::Velocity, max_velocity, 2),
        ));
    }

    cut(&mut sections, SummaryKind::Worst, &mut rows);
    rows.extend(crate::features::foam::summary_rows(project));
    cut(&mut sections, SummaryKind::Foam, &mut rows);
    for (index, pump) in meta.pumps.iter().enumerate() {
        let label = if pump.label.trim().is_empty() {
            format!("P{}", index + 1)
        } else {
            pump.label.clone()
        };
        rows.push((
            tf("fmt.pump_pumpe", &[("label", &label)]),
            tf(
                "fmt.pump_duty",
                &[
                    ("flow", &units.format(Quantity::Flow, pump.flow_l_min, 2)),
                    ("head", &units.format(Quantity::Pressure, pump.head_bar, 3)),
                    (
                        "suction",
                        &units.format(Quantity::Pressure, pump.suction_bar, 3),
                    ),
                    (
                        "discharge",
                        &units.format(Quantity::Pressure, pump.discharge_bar, 3),
                    ),
                    (
                        "required",
                        &pump
                            .required_outlet_bar
                            .map(|required| {
                                tf(
                                    "fmt.required_bar",
                                    &[("required", &units.format(Quantity::Pressure, required, 3))],
                                )
                            })
                            .unwrap_or_default(),
                    ),
                ],
            ),
        ));
    }
    cut(&mut sections, SummaryKind::Pumps, &mut rows);
    rows.push((
        t("fmt.program_programm").to_string(),
        format!("{PROGRAM_NAME} {}", env!("CARGO_PKG_VERSION")),
    ));
    cut(&mut sections, SummaryKind::About, &mut rows);
    sections
}

/// Pipe flow as every output prints it, l/min: the magnitude.
/// An output that needs the direction shows it separately (the drawing labels
/// draw an arrow), never through the sign.
pub(crate) fn pipe_flow_l_min(result: &spri_model::PipeResult) -> f64 {
    result.flow.l_min().abs()
}

/// Warning lines with their codes.
pub fn warning_lines(project: &Project) -> Vec<String> {
    project
        .results
        .as_ref()
        .map(|results| {
            results
                .warnings
                .iter()
                .map(|warning| format!("[{}] {}", warning.code, warning.message))
                .collect()
        })
        .unwrap_or_default()
}

fn design_area_text(project: &Project) -> String {
    let units = crate::units::current();
    match crate::features::dry::design_area_of_results(project) {
        Some(area) => design_area_line(area),
        None => {
            let mut parts = Vec::new();
            if crate::features::dry::run_header(project).design_area_m2 > 0.0 {
                parts.push(units.format(
                    Quantity::Area,
                    crate::features::dry::run_header(project).design_area_m2,
                    2,
                ));
            }
            if crate::features::dry::run_header(project).design_density_mm_min > 0.0 {
                parts.push(units.format(
                    Quantity::Density,
                    crate::features::dry::run_header(project).design_density_mm_min,
                    2,
                ));
            }
            if parts.is_empty() {
                "-".to_string()
            } else {
                parts.join(", ")
            }
        }
    }
}

fn design_area_line(area: &DesignArea) -> String {
    let units = crate::units::current();
    let mut text = if area.label.trim().is_empty() {
        area.number.clone()
    } else {
        format!("{} ({})", area.number, area.label)
    };
    if area.area_m2 > 0.0 {
        let _ = write!(text, " — {}", units.format(Quantity::Area, area.area_m2, 2));
    }
    if area.target_density_mm_min > 0.0 {
        let _ = write!(
            text,
            " — {}",
            units.format(Quantity::Density, area.target_density_mm_min, 2)
        );
    }
    if area.sprinkler_count > 0 {
        let _ = write!(
            text,
            " — {}",
            tf("fmt.sprinkler_count", &[("count", &area.sprinkler_count)])
        );
    }
    text
}

fn node_text(project: &Project, id: NodeId) -> String {
    project
        .network
        .nodes
        .get(&id)
        .map(|node| {
            if node.number.trim().is_empty() {
                node.label.clone()
            } else {
                node.number.clone()
            }
        })
        .unwrap_or_default()
}

fn dn_text(units: Units, dn: i32) -> String {
    match (dn > 0, units) {
        (false, _) => String::new(),
        (true, Units::Metric) => format!("DN{dn}"),
        (true, Units::Us) => units.format(Quantity::Diameter, f64::from(dn), 2),
    }
}

fn pressure_text(value: Option<f64>) -> String {
    let units = crate::units::current();
    value
        .map(|value| units.format(Quantity::Pressure, value, 3))
        .unwrap_or_else(|| "-".to_string())
}

fn text(value: &str) -> String {
    if value.trim().is_empty() {
        "-".to_string()
    } else {
        value.to_string()
    }
}

fn csv_line(fields: &[String]) -> String {
    let mut line = fields
        .iter()
        .map(|field| csv_field(field))
        .collect::<Vec<_>>()
        .join(";");
    line.push('\n');
    line
}

fn csv_field(value: &str) -> String {
    if value.contains([';', '"', '\n', '\r']) {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_string()
    }
}

// ---------------------------------------------------------------------------
// PDF writer
// ---------------------------------------------------------------------------

/// Text the built-in Helvetica (WinAnsi) can print: the few symbols the
/// report uses outside that set are spelled out, anything else becomes `?`.
/// The one place every PDF text passes (`PdfWriter::write_text`).
/// [`pdf_safe`] for the report layout writer (`report_pdf`).
pub(crate) fn pdf_safe_text(text: &str) -> String {
    pdf_safe(text)
}

fn pdf_safe(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '☒' => out.push_str("[x]"),
            '☐' => out.push_str("[ ]"),
            '✓' | '✔' => out.push_str("OK"),
            '✗' | '✖' => out.push('X'),
            'ρ' => out.push_str("rho"),
            'ν' => out.push_str("nu"),
            '≥' => out.push_str(">="),
            '≤' => out.push_str("<="),
            'Σ' => out.push_str("Sum "),
            'Δ' => out.push('d'),
            '⚠' => out.push('!'),
            c if (c as u32) < 0x100 || "–—…€‘’‚“”„•‰™†‡ˆ˜Šš›œŽžŸ".contains(c) => {
                out.push(c)
            }
            _ => out.push('?'),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use spri_model::{NodeId, PipeId, Project, ProjectHeader};
    use spri_model::{Supply, SupplyKind};

    fn demo_project() -> Project {
        let mut project = Project::new();
        project.tables = spri_catalog::project_tables::native_default_tables();
        project.header = ProjectHeader {
            object_name: "Demo".to_string(),
            project_number: "P-1".to_string(),
            standard: "VdS".to_string(),
            ..ProjectHeader::default()
        };
        project
    }

    fn demo_meta() -> ReportMeta {
        ReportMeta {
            drawing_file: "demo.dwg".to_string(),
            generated_at: "2026-11-09 12:00 UTC".to_string(),
            available_bar: Some(5.0),
            required_bar: Some(3.2),
            ..ReportMeta::default()
        }
    }

    #[test]
    fn pipe_table_lists_fittings_and_the_equivalent_length() {
        use spri_model::network::{FittingCount, FittingKind, Node, Pipe, PipeRole};
        use spri_model::{Length, NodeId, PipeId};

        let mut project = demo_project();
        let from = NodeId::new();
        let to = NodeId::new();
        project.network.insert_node(Node::new(from, "1"));
        project.network.insert_node(Node::new(to, "2"));
        let mut pipe = Pipe::new(PipeId::new(), "R1", from, to, PipeRole::Strangrohr);
        pipe.nominal_dn = 50;
        pipe.inner_diameter = Length::from_mm(53.0);
        pipe.length = Length::from_m(10.0);
        pipe.fittings = vec![
            FittingCount::new(FittingKind::Bogen, 2),
            FittingCount::new(FittingKind::TStueck, 1),
        ];
        pipe.extra_equivalent_length = Length::from_m(0.5);
        project.network.insert_pipe(pipe);

        let table = crate::calc::export::pressure_loss_table(&project);
        let fittings_column = table
            .headers
            .iter()
            .position(|header| header == "Fittings and devices")
            .expect("fittings header");
        let hydraulic_column = table
            .headers
            .iter()
            .position(|header| header.starts_with("Total equivalent length"))
            .expect("hydraulic length header");
        let row: Vec<String> = table
            .rows
            .first()
            .expect("pipe row")
            .cells
            .iter()
            .map(|cell| cell.joined())
            .collect();
        assert_eq!(row[fittings_column], "2B+ 1T (SL: 0.50)");
        // DN50: 10 m + 2 × 0.69 m (Bogen) + 1 × 2.91 m (T) + 0.5 m Sonderlänge.
        let value: f64 = row[hydraulic_column].parse().expect("number");
        assert!(
            (value - (10.0 + 2.0 * 0.69 + 2.91 + 0.5)).abs() < 1e-3,
            "{value}"
        );
    }

    #[test]
    fn pressure_loss_table_prints_the_golden_decimals() {
        use spri_model::network::{Node, Pipe, PipeRole};
        use spri_model::results::{NodeResult, PipeResult, Results};
        use spri_model::{Flow, Length, Pressure};

        let mut project = demo_project();
        let from = NodeId::new();
        let to = NodeId::new();
        project.network.insert_node(Node::new(from, "40"));
        project.network.insert_node(Node::new(to, "27"));
        let mut pipe = Pipe::new(PipeId::new(), "V 20-7", from, to, PipeRole::Strangrohr);
        pipe.nominal_dn = 65;
        pipe.inner_diameter = Length::from_mm(68.0);
        pipe.length = Length::from_m(2.5);
        project.network.insert_pipe(pipe.clone());
        let mut results = Results::default();
        results.node.insert(
            from,
            NodeResult {
                pressure: Pressure::from_bar(2.116),
                velocity_pressure: None,
                head_m: None,
                connected: true,
            },
        );
        results.node.insert(
            to,
            NodeResult {
                pressure: Pressure::from_bar(2.098),
                velocity_pressure: None,
                head_m: None,
                connected: true,
            },
        );
        results.pipe.insert(
            pipe.id,
            PipeResult {
                flow: Flow::from_l_min(437.8),
                velocity_m_s: 1.91,
                friction_loss: Pressure::from_bar(0.1),
                static_loss: Pressure::from_bar(0.0),
                total_loss: Pressure::from_bar(0.018),
            },
        );
        project.results = Some(results);

        let table = crate::calc::export::pressure_loss_table(&project);
        let row: Vec<String> = table
            .rows
            .first()
            .expect("pipe row")
            .cells
            .iter()
            .map(|cell| cell.joined())
            .collect();
        assert_eq!(row[3], "2.098", "p_beg: 3 decimals");
        assert_eq!(row[6], "437.8", "Q: 1 decimal");
        assert_eq!(row[8], "2.50", "length: 2 decimals");
        assert_eq!(row[11], "0.0400", "friction gradient: 4 decimals");
        assert_eq!(row[13], "0.0180", "Δp total: 4 decimals");
        assert_eq!(row[14], "2.116", "p_end: 3 decimals");
        assert_eq!(row[15], "1.91", "v: 2 decimals");
    }

    #[test]
    fn pressure_loss_table_uses_the_v2_04_column_set_and_order() {
        let table = crate::calc::export::pressure_loss_table(&demo_project());
        assert_eq!(table.headers.len(), 18, "{:?}", table.headers);
        assert_eq!(table.headers[0], "Pipe");
        assert_eq!(table.headers[1], "From node");
        assert_eq!(table.headers[2], "To node");
        assert!(table.headers[3].starts_with("Pressure, start"));
        assert_eq!(table.headers[4], "K-factor");
        assert!(table.headers[5].starts_with("Sprinkler flow"));
        assert!(table.headers[6].starts_with("Total flow"));
        assert!(table.headers[7].starts_with("Nominal size"));
        assert!(table.headers[8].starts_with("Pipe length"));
        assert_eq!(table.headers[9], "Fittings and devices");
        assert!(table.headers[10].starts_with("Total equivalent length"));
        assert!(table.headers[11].starts_with("Friction loss"));
        assert!(table.headers[12].starts_with("Elevation change"));
        assert!(table.headers[13].starts_with("Pressure difference"));
        assert!(table.headers[14].starts_with("Pressure, end"));
        assert!(table.headers[15].starts_with("Velocity"));
        // Flow-time column, before the remarks.
        assert!(table.headers[16].starts_with("Water arrival time"));
        assert_eq!(table.headers[17], "Notes");
        assert!(!table.headers.iter().any(|header| header == "C"));
        assert!(!table.headers.iter().any(|header| header == "Direction"));
    }

    #[test]
    fn pressure_loss_pages_are_strictly_thirty_rows() {
        let rows: Vec<Vec<String>> = (0..65).map(|index| vec![index.to_string()]).collect();
        let pages = pressure_loss_pages(&rows);
        assert_eq!(pages.len(), 3);
        assert_eq!(pages[0].len(), 30);
        assert_eq!(pages[1].len(), 30);
        assert_eq!(pages[2].len(), 5);
        assert!(pages
            .windows(2)
            .all(|pair| pair[0].last() != pair[1].first()));
    }

    #[test]
    fn verdict_compares_available_with_required() {
        let meta = demo_meta();
        assert!(crate::calc::export::supply_verdict_text(
            &meta,
            crate::calc::export::VerdictStyle::Short
        )
        .contains("adequate"));
        let insufficient = ReportMeta {
            available_bar: Some(2.0),
            required_bar: Some(3.0),
            ..meta
        };
        assert!(crate::calc::export::supply_verdict_text(
            &insufficient,
            crate::calc::export::VerdictStyle::Short
        )
        .contains("inadequate"));
    }

    #[test]
    fn csv_has_one_section_per_table_and_a_header() {
        let csv = csv_text(&demo_project());
        assert!(csv.starts_with(BOM));
        assert!(csv.contains("# Pipes"));
        assert!(csv.contains("# Sprinklers"));
        assert!(csv.contains("# Nodes"));
        assert!(csv.contains("From node"));
    }

    #[test]
    fn pdf_starts_with_the_pdf_signature() {
        let bytes = pdf_bytes(&demo_project(), &demo_meta()).expect("pdf bytes");
        assert!(bytes.starts_with(b"%PDF"));
        // The writer must not attribute the document to another product.
        let illustrator = b"Adobe Illustrator";
        assert!(
            !bytes
                .windows(illustrator.len())
                .any(|window| window == illustrator),
            "PDF still names Adobe Illustrator as creator"
        );
        let creator = b"(Open Sprink)";
        assert!(
            bytes.windows(creator.len()).any(|window| window == creator),
            "PDF does not carry our optional-content creator"
        );
    }

    #[test]
    fn pdf_report_contains_the_curve_chart_section() {
        let mut project = demo_project();
        let node = NodeId::new();
        project
            .network
            .insert_node(spri_model::network::Node::new(node, "E0"));
        let mut supply = Supply::new(spri_model::SupplyId::new(), "E1", node);
        supply.kind = SupplyKind::FixedPressure(spri_model::Pressure::from_bar(5.0));
        supply.label = "Feed main".to_string();
        project.network.insert_supply(supply);
        let with_chart = pdf_bytes(&project, &demo_meta()).expect("pdf bytes");
        let empty = pdf_bytes(&demo_project(), &ReportMeta::default()).expect("pdf bytes");
        assert!(with_chart.starts_with(b"%PDF"));
        assert!(
            with_chart.len() > empty.len(),
            "chart adds drawing operators: {} vs {}",
            with_chart.len(),
            empty.len()
        );
    }

    #[test]
    fn xlsx_has_one_sheet_per_planned_page_kind() {
        // The workbook follows the report's page plan (the
        // pressure-loss pages share one sheet).
        use crate::calc::report_pages::{page_plan, page_title, ReportOptions};
        let project = demo_project();
        let bytes = xlsx_bytes(&project, &demo_meta()).expect("xlsx bytes");
        assert!(bytes.starts_with(b"PK\x03\x04"));
        let plan = page_plan(
            &project,
            &ReportOptions::from_project(&project),
            report_tables(&project).pipes.rows.len(),
        );
        let mut kinds: Vec<&str> = plan.iter().map(|page| page_title(page.kind)).collect();
        kinds.dedup();
        assert!(kinds.len() >= 2, "cover and pressure-loss pages at least");
        for (index, title) in kinds.iter().enumerate() {
            let entry = format!("xl/worksheets/sheet{}.xml", index + 1);
            assert!(
                bytes
                    .windows(entry.len())
                    .any(|window| window == entry.as_bytes()),
                "XLSX sheet {entry} ({title}) missing"
            );
        }
        let next = format!("xl/worksheets/sheet{}.xml", kinds.len() + 1);
        assert!(
            !bytes
                .windows(next.len())
                .any(|window| window == next.as_bytes()),
            "one sheet per page kind, no more"
        );
    }
    #[test]
    fn parity_cover_design_area_and_worst_sprinkler_rows_exist() {
        use spri_model::network::{Emitter, EmitterKind, Node, Pipe, PipeRole};
        use spri_model::results::{EmitterResult, PipeResult, Results};
        use spri_model::units::{Flow, Length, Pressure};
        use spri_model::{EmitterId, NodeId, PipeId};

        let mut project = demo_project();
        let feed = NodeId::new();
        let head = NodeId::new();
        project.network.insert_node(Node::new(feed, "1"));
        project.network.insert_node(Node::new(head, "2"));
        let mut emitter = Emitter::new(EmitterId::new(), "S1", EmitterKind::Sprinkler, head);
        emitter.min_pressure = Some(Pressure::from_bar(0.5));
        let emitter_id = emitter.id;
        project.network.insert_emitter(emitter);
        let mut pipe = Pipe::new(PipeId::new(), "R1", feed, head, PipeRole::Strangrohr);
        pipe.nominal_dn = 50;
        pipe.inner_diameter = Length::from_mm(53.0);
        let pipe_id = pipe.id;
        project.network.insert_pipe(pipe);
        let mut area = DesignArea::new(spri_model::DesignAreaId::new(), "1", 5.0, 72.0);
        area.storage_height_m = 3.0;
        area.max_spacing_m = 4.0;
        project.design_areas.push(area);
        let mut results = Results::default();
        results.emitter.insert(
            emitter_id,
            EmitterResult {
                flow: Flow::from_l_min(80.0),
                pressure: Pressure::from_bar(1.0),
                connected: true,
            },
        );
        results.pipe.insert(
            pipe_id,
            PipeResult {
                flow: Flow::from_l_min(80.0),
                velocity_m_s: 2.0,
                friction_loss: Pressure::from_bar(0.1),
                static_loss: Pressure::from_bar(0.0),
                total_loss: Pressure::from_bar(0.1),
            },
        );
        results.summary.total_supply = Flow::from_l_min(80.0);
        project.results = Some(results);
        let meta = ReportMeta {
            diagram: Some(crate::calc::export::SupplyDiagram {
                available: vec![(0.0, 5.0), (100.0, 4.0)],
                design: Some((80.0, 4.0)),
                operating: (80.0, 4.5),
                exponent: 1.85,
                verdict: crate::calc::export::SupplyVerdict::Ok,
                design_error: None,
            }),
            supply_flow_l_min: Some(80.0),
            available_bar: Some(4.5),
            required_bar: Some(4.0),
            ..ReportMeta::default()
        };
        let rows = summary_rows(&project, &meta);
        let keys: Vec<&str> = rows.iter().map(|(label, _)| label.as_str()).collect();
        for key in [
            "Required pressure at the source (P demand)",
            "Pressure safety margin",
            "Flow margin",
            "Design area: area",
            "Design area: storage height",
            "Most demanding sprinkler (pipe / sprinkler)",
            "Most demanding sprinkler: minimum pressure",
            "Max. velocity",
        ] {
            assert!(keys.contains(&key), "missing {key}: {keys:?}");
        }
    }
    #[test]
    fn optional_tables_use_the_shared_hydraulic_length_and_stored_fittings() {
        use spri_model::network::{FittingCount, FittingKind, Node, Pipe, PipeRole};
        use spri_model::{Length, NodeId, PipeId};

        let mut project = demo_project();
        let from = NodeId::new();
        let to = NodeId::new();
        project.network.insert_node(Node::new(from, "1"));
        project.network.insert_node(Node::new(to, "2"));
        let mut pipe = Pipe::new(PipeId::new(), "P1", from, to, PipeRole::Strangrohr);
        pipe.nominal_dn = 50;
        pipe.inner_diameter = Length::from_mm(53.0);
        pipe.length = Length::from_m(10.0);
        pipe.fittings = vec![FittingCount::new(FittingKind::Bogen, 1)];
        project.network.insert_pipe(pipe.clone());

        let expected = spri_calc::pipe_hydraulic_length_with_table(
            &project,
            &default_equivalent_table(),
            &crate::calc::calc_options_for_results(&project),
            &pipe,
        )
        .expect("hydraulic length")
        .hydraulic_m();
        let equivalent = equivalent_length_table(&project);
        assert_eq!(equivalent.rows.len(), 1);
        assert_eq!(equivalent.rows[0][0], "P1");
        let hydraulic: f64 = equivalent.rows[0][4].parse().expect("hydraulic length");
        assert!(
            (hydraulic - expected).abs() < 0.005,
            "equivalent page {hydraulic} m vs pipe_hydraulic_length_with_table {expected} m"
        );
        let equivalent_length: f64 = equivalent.rows[0][3].parse().expect("equivalent length");
        assert!(equivalent_length > 0.0);

        let fittings = fitting_table(&project);
        assert_eq!(fittings.rows.len(), 1);
        assert_eq!(fittings.rows[0][1], "B");
        assert_eq!(fittings.rows[0][2], "1");

        let pipes = pipe_list_table(&project);
        assert_eq!(pipes.rows.len(), 1);
        assert_eq!(pipes.rows[0][1], "DN50");
    }
    #[test]
    fn pdf_walks_the_same_page_plan_as_html() {
        use crate::calc::report_pages::{page_plan, ReportOptions};
        use spri_model::network::{Node, Pipe, PipeRole};
        let mut project = demo_project();
        let from = NodeId::new();
        let to = NodeId::new();
        project.network.insert_node(Node::new(from, "1"));
        project.network.insert_node(Node::new(to, "2"));
        project.network.insert_pipe(Pipe::new(
            PipeId::new(),
            "P1",
            from,
            to,
            PipeRole::Strangrohr,
        ));
        let meta = demo_meta();
        let plan = page_plan(&project, &ReportOptions::default(), 1);
        let bytes = pdf_bytes(&project, &meta).expect("pdf bytes");
        let count = |needle: &[u8]| {
            bytes
                .windows(needle.len())
                .filter(|window| *window == needle)
                .count()
        };
        let pages = count(b"/Type/Page") - count(b"/Type/Pages");
        assert_eq!(
            pages,
            plan.len(),
            "PDF pages {pages} vs shared page plan {}",
            plan.len()
        );
    }

    #[test]
    fn pdf_cover_walks_the_three_line_header_blocks() {
        // The PDF writer prints `CoverHead.addresses` from the same
        // `cover_blocks` model as the HTML report; every line must reach the
        // writer without being dropped or reordered.
        let mut project = demo_project();
        project.header.set_installer_lines([
            "pdf installer 1".to_string(),
            "pdf installer 2".to_string(),
            "pdf installer 3".to_string(),
        ]);
        project.header.set_operator_lines([
            "pdf operator 1".to_string(),
            "pdf operator 2".to_string(),
            "pdf operator 3".to_string(),
        ]);
        project.header.set_project_number_lines([
            "pdf number 1".to_string(),
            "pdf number 2".to_string(),
            "pdf number 3".to_string(),
        ]);
        project.header.set_building_lines([
            "pdf building 1".to_string(),
            "pdf building 2".to_string(),
            "pdf building 3".to_string(),
        ]);
        let blocks = crate::calc::export::cover_blocks(&project, &demo_meta());
        let Some(crate::calc::report_doc::Block::CoverHead(head)) = blocks.first() else {
            panic!("first block is the cover head");
        };
        let headings: Vec<&str> = head.addresses.iter().map(|(h, _)| h.as_str()).collect();
        assert_eq!(
            headings,
            [
                "Installing contractor",
                "Owner / occupant",
                "Project number",
                "Building"
            ]
        );
        for (_, lines) in &head.addresses {
            assert_eq!(lines.len(), 3);
            assert!(lines.iter().all(|line| line.starts_with("pdf ")));
        }
        let bytes = pdf_bytes(&project, &demo_meta()).expect("PDF report renders");
        assert!(bytes.starts_with(b"%PDF"));
        // The PDF's first page is the cover; the text layer must carry every
        // header line (not just the block model).
        let document = printpdf::lopdf::Document::load_mem(&bytes).expect("parse PDF");
        let text = document.extract_text(&[1]).expect("PDF text layer");
        for line in [
            "pdf installer 1",
            "pdf installer 2",
            "pdf installer 3",
            "pdf operator 1",
            "pdf number 1",
            "pdf building 1",
        ] {
            assert!(text.contains(line), "PDF text misses {line:?}: {text}");
        }
    }
}
