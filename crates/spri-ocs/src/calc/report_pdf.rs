//! The printed PDF report.
//!
//! Two layouts over the same document model ([`crate::calc::report_doc`]) and tables:
//!
//! * **Classic** (default) is the full printout: a cover with the address blocks,
//!   the design basis and the verdict, then the full pressure-loss table on landscape pages with
//!   every classic column, then sprinklers, nodes, hydrants, warnings and the optional lists.
//! * **Compact** is a short modern summary: one cover page with the verdict and the key figures,
//!   a nine-column pipe table, the sprinklers and the warnings.
//!
//! Every page carries a header band (section, project, drawing) and a footer (program, date,
//! "page n of N"). Pages are first laid out into a display list, so the page count is known when
//! the frames are drawn. Column widths come from the real Helvetica glyph widths of the content;
//! headers are split into a name line and a unit line; numbers are right-aligned; rows are
//! striped; a table repeats its header after a page break; columns that are empty in every row
//! are left out.

use crate::calc::export::ReportMeta;
use crate::calc::export_formats::ExportFormatError;
use crate::calc::pdf_chart::{self, ChartShape};
use crate::calc::report_doc::{Block, State, Table};
use crate::i18n::t;
use printpdf::{BuiltinFont, Mm, PdfDocument};
use spri_model::Project;

/// Which layout the PDF uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Layout {
    /// VdS style, every column (default).
    #[default]
    Classic,
    /// Short modern summary.
    Compact,
}

// --- page geometry (mm) ---------------------------------------------------------------------

const PORTRAIT: (f64, f64) = (210.0, 297.0);
const LANDSCAPE: (f64, f64) = (297.0, 210.0);
const SIDE: f64 = 14.0;
const BODY_TOP_GAP: f64 = 22.0;
const BODY_BOTTOM: f64 = 18.0;

// --- colours ----------------------------------------------------------------------------------

type Rgb = (f32, f32, f32);
const INK: Rgb = (0.11, 0.13, 0.16);
const MUTED: Rgb = (0.40, 0.44, 0.49);
const ACCENT: Rgb = (0.07, 0.30, 0.45);
const RULE: Rgb = (0.78, 0.81, 0.85);
const STRIPE: Rgb = (0.955, 0.965, 0.975);
const HEAD_FILL: Rgb = (0.90, 0.93, 0.96);
const TINT: Rgb = (0.81, 0.88, 0.96);
const OK: Rgb = (0.10, 0.48, 0.22);
const BAD: Rgb = (0.70, 0.14, 0.10);
const UNKNOWN: Rgb = (0.38, 0.40, 0.44);

// --- display list -----------------------------------------------------------------------------

enum Op {
    Text {
        x: f64,
        y: f64,
        size: f32,
        bold: bool,
        color: Rgb,
        text: String,
    },
    Rect {
        x: f64,
        y: f64,
        w: f64,
        h: f64,
        fill: Rgb,
    },
    Line {
        x1: f64,
        y1: f64,
        x2: f64,
        y2: f64,
        width_pt: f32,
        color: Rgb,
    },
    Shape(ChartShape),
}

struct Page {
    landscape: bool,
    section: String,
    ops: Vec<Op>,
}

/// Lays content out top to bottom over pages.
struct Doc {
    pages: Vec<Page>,
    y: f64,
    project_line: String,
    footer_left: String,
    first_number: u32,
}

impl Doc {
    fn new(project_line: String, footer_left: String, first_number: u32) -> Self {
        Self {
            pages: Vec::new(),
            y: 0.0,
            project_line,
            footer_left,
            first_number,
        }
    }

    fn size(&self) -> (f64, f64) {
        match self.pages.last() {
            Some(page) if page.landscape => LANDSCAPE,
            _ => PORTRAIT,
        }
    }

    fn width(&self) -> f64 {
        self.size().0 - 2.0 * SIDE
    }

    fn landscape(&self) -> bool {
        self.pages.last().is_some_and(|page| page.landscape)
    }

    fn section(&self) -> String {
        self.pages
            .last()
            .map(|page| page.section.clone())
            .unwrap_or_default()
    }

    fn new_page(&mut self, landscape: bool, section: &str) {
        self.pages.push(Page {
            landscape,
            section: section.to_string(),
            ops: Vec::new(),
        });
        self.y = self.size().1 - BODY_TOP_GAP;
    }

    /// Room for `height` mm on the current page, else a new page of the same kind.
    fn ensure(&mut self, height: f64) -> bool {
        if self.pages.is_empty() || self.y - height < BODY_BOTTOM {
            let landscape = self.landscape();
            let section = self.section();
            self.new_page(landscape, &section);
            return true;
        }
        false
    }

    fn op(&mut self, op: Op) {
        if let Some(page) = self.pages.last_mut() {
            page.ops.push(op);
        }
    }

    fn text(&mut self, x: f64, y: f64, size: f32, bold: bool, color: Rgb, text: &str) {
        if text.is_empty() {
            return;
        }
        self.op(Op::Text {
            x,
            y,
            size,
            bold,
            color,
            text: text.to_string(),
        });
    }

    fn text_right(&mut self, right: f64, y: f64, size: f32, bold: bool, color: Rgb, text: &str) {
        let width = text_width(text, size, bold);
        self.text(right - width, y, size, bold, color, text);
    }

    fn rect(&mut self, x: f64, y: f64, w: f64, h: f64, fill: Rgb) {
        self.op(Op::Rect { x, y, w, h, fill });
    }

    fn hline(&mut self, x1: f64, x2: f64, y: f64, width_pt: f32, color: Rgb) {
        self.op(Op::Line {
            x1,
            y1: y,
            x2,
            y2: y,
            width_pt,
            color,
        });
    }

    // --- blocks -----------------------------------------------------------------------------

    fn title(&mut self, title: &str, subtitle: &str) {
        self.ensure(20.0);
        self.text(SIDE, self.y - 6.0, 20.0, true, ACCENT, title);
        self.y -= 10.0;
        if !subtitle.trim().is_empty() {
            for line in wrap(subtitle, self.width(), 9.5, false) {
                self.text(SIDE, self.y - 3.5, 9.5, false, MUTED, &line);
                self.y -= 4.6;
            }
        }
        self.y -= 3.0;
    }

    fn heading(&mut self, text: &str) {
        // A heading never ends a page alone.
        self.ensure(18.0);
        self.y -= 3.0;
        self.text(SIDE, self.y - 4.0, 11.0, true, ACCENT, text);
        self.y -= 5.6;
        let right = SIDE + self.width();
        self.hline(SIDE, right, self.y, 0.6, ACCENT);
        self.y -= 3.0;
    }

    fn paragraph(&mut self, text: &str, color: Rgb) {
        for line in wrap(text, self.width(), 8.5, false) {
            self.ensure(4.6);
            self.text(SIDE, self.y - 3.2, 8.5, false, color, &line);
            self.y -= 4.3;
        }
        self.y -= 1.5;
    }

    /// The verdict as a coloured panel: a bar in the state colour and the text beside it.
    fn verdict(&mut self, state: State, text: &str) {
        let color = state_color(state);
        let lines = wrap(text, self.width() - 10.0, 11.0, true);
        let height = 6.0 + lines.len() as f64 * 5.4;
        self.ensure(height + 2.0);
        let top = self.y;
        self.rect(SIDE, top - height, self.width(), height, tint_of(color));
        self.rect(SIDE, top - height, 1.6, height, color);
        let mut y = top - 5.6;
        for line in &lines {
            self.text(SIDE + 6.0, y, 11.0, true, color, line);
            y -= 5.4;
        }
        self.y = top - height - 3.0;
    }

    /// Label/value rows in `columns` side-by-side columns (values right-aligned in each).
    fn key_values(&mut self, rows: &[(String, String)], columns: usize) {
        let rows: Vec<&(String, String)> = rows
            .iter()
            .filter(|(label, value)| !label.trim().is_empty() && !is_blank(value))
            .collect();
        if rows.is_empty() {
            return;
        }
        let columns = columns.max(1);
        let gap = 8.0;
        let column_width = (self.width() - gap * (columns - 1) as f64) / columns as f64;
        let per_column = rows.len().div_ceil(columns);
        let row_height = 4.9;
        let mut index = 0;
        while index < per_column {
            let fit = (((self.y - BODY_BOTTOM) / row_height).floor() as usize).max(1);
            if self.y - row_height < BODY_BOTTOM {
                self.ensure(row_height * 2.0);
                continue;
            }
            let take = fit.min(per_column - index);
            let top = self.y;
            for column in 0..columns {
                let x = SIDE + column as f64 * (column_width + gap);
                for line in 0..take {
                    let Some((label, value)) = rows.get(column * per_column + index + line) else {
                        continue;
                    };
                    let y = top - line as f64 * row_height;
                    if line % 2 == 0 {
                        self.rect(x, y - row_height, column_width, row_height, STRIPE);
                    }
                    let value_width = text_width(value, 8.5, true).min(column_width * 0.68);
                    let label = fit_text(label, column_width - value_width - 4.0, 8.5, false);
                    self.text(x + 1.5, y - 3.4, 8.5, false, MUTED, &label);
                    let value = fit_text(value, column_width * 0.68, 8.5, true);
                    self.text_right(x + column_width - 1.5, y - 3.4, 8.5, true, INK, &value);
                }
            }
            self.y = top - take as f64 * row_height - 2.0;
            index += take;
            if index < per_column {
                self.ensure(f64::MAX);
            }
        }
        self.y -= 2.0;
    }

    /// The cover's address blocks in a row of boxes (empty blocks are left out).
    fn addresses(&mut self, blocks: &[(String, Vec<String>)]) {
        let blocks: Vec<&(String, Vec<String>)> = blocks
            .iter()
            .filter(|(_, lines)| lines.iter().any(|line| !line.trim().is_empty()))
            .collect();
        if blocks.is_empty() {
            return;
        }
        let count = blocks.len();
        let gap = 4.0;
        let width = (self.width() - gap * (count - 1) as f64) / count as f64;
        let lines = blocks.iter().map(|(_, l)| l.len()).max().unwrap_or(1);
        let height = 8.0 + lines as f64 * 4.3;
        self.ensure(height + 3.0);
        let top = self.y;
        for (index, (heading, block_lines)) in blocks.iter().enumerate() {
            let x = SIDE + index as f64 * (width + gap);
            self.rect(x, top - height, width, height, STRIPE);
            self.rect(x, top - 0.8, width, 0.8, ACCENT);
            self.text(
                x + 2.5,
                top - 5.0,
                7.5,
                true,
                MUTED,
                &heading.to_uppercase(),
            );
            for (line_index, line) in block_lines.iter().enumerate() {
                let line = fit_text(line, width - 5.0, 9.0, line_index == 0);
                self.text(
                    x + 2.5,
                    top - 9.6 - line_index as f64 * 4.3,
                    9.0,
                    line_index == 0,
                    INK,
                    &line,
                );
            }
        }
        self.y = top - height - 4.0;
    }

    /// A data table with a header band, striped rows, per-column widths and right-aligned
    /// numbers; the header repeats after a page break.
    fn table(&mut self, table: &PrintTable) {
        let table = table.without_empty_columns().folded(self.landscape());
        if table.headers.is_empty() {
            return;
        }
        let size: f32 = if table.headers.len() > 12 { 6.8 } else { 7.6 };
        let row_height = f64::from(size) * 0.62;
        let available = self.width();
        let headers: Vec<(String, String)> = table
            .headers
            .iter()
            .map(|header| split_header(header))
            .collect();
        // Natural widths: the widest cell or header word, plus padding.
        let mut want: Vec<f64> = headers
            .iter()
            .map(|(name, unit)| {
                let word = name
                    .split_whitespace()
                    .map(|word| text_width(word, size, true))
                    .fold(0.0, f64::max);
                word.max(text_width(unit, size - 0.8, false))
            })
            .collect();
        for row in &table.rows {
            for (column, cell) in row.iter().enumerate() {
                if let Some(slot) = want.get_mut(column) {
                    *slot = slot.max(text_width(cell, size, false).min(55.0));
                }
            }
        }
        let padding = 3.0;
        let natural: f64 = want.iter().map(|w| w + padding).sum();
        let widths: Vec<f64> = if natural <= available {
            // Spread the spare width evenly so the table spans the page.
            let extra = (available - natural) / want.len() as f64;
            want.iter().map(|w| w + padding + extra).collect()
        } else {
            want.iter()
                .map(|w| (w + padding) * available / natural)
                .collect()
        };
        let header_lines: Vec<Vec<String>> = headers
            .iter()
            .zip(&widths)
            .map(|((name, _), width)| {
                let mut lines = wrap(name, width - padding, size, true);
                lines.truncate(2);
                lines
            })
            .collect();
        let name_lines = header_lines.iter().map(Vec::len).max().unwrap_or(1);
        let has_units = headers.iter().any(|(_, unit)| !unit.is_empty());
        let header_height =
            2.4 + name_lines as f64 * (row_height - 0.4) + if has_units { row_height } else { 0.0 };

        let draw_header = |doc: &mut Self| {
            let top = doc.y;
            doc.rect(
                SIDE,
                top - header_height,
                available,
                header_height,
                HEAD_FILL,
            );
            let mut x = SIDE;
            for (column, width) in widths.iter().enumerate() {
                let right = table.numeric.get(column).copied().unwrap_or(false);
                for (line_index, line) in header_lines[column].iter().enumerate() {
                    let y = top - 3.2 - line_index as f64 * (row_height - 0.4);
                    if right {
                        doc.text_right(x + width - 1.5, y, size, true, INK, line);
                    } else {
                        doc.text(x + 1.5, y, size, true, INK, line);
                    }
                }
                let unit = &headers[column].1;
                if !unit.is_empty() {
                    let y = top - 3.2 - name_lines as f64 * (row_height - 0.4);
                    let unit = fit_text(unit, width - 2.0, size - 0.8, false);
                    if right {
                        doc.text_right(x + width - 1.5, y, size - 0.8, false, MUTED, &unit);
                    } else {
                        doc.text(x + 1.5, y, size - 0.8, false, MUTED, &unit);
                    }
                }
                x += width;
            }
            doc.y = top - header_height;
        };

        if let Some(title) = &table.title {
            self.heading(title);
        }
        self.ensure(header_height + 3.0 * row_height);
        draw_header(self);
        for (index, row) in table.rows.iter().enumerate() {
            // In a narrow table (the standard check) text cells wrap, up to four lines, instead of
            // being cut off; the wide result tables keep one line per row (fixed pages).
            let wraps = table.headers.len() <= 4;
            let cell_lines: Vec<Vec<String>> = widths
                .iter()
                .enumerate()
                .map(|(column, width)| {
                    let cell = row.get(column).map(String::as_str).unwrap_or("");
                    if !wraps || table.numeric.get(column).copied().unwrap_or(false) {
                        vec![fit_text(cell, width - 2.5, size, false)]
                    } else {
                        let mut lines = wrap(cell, width - 2.5, size, false);
                        if lines.len() > 4 {
                            lines.truncate(4);
                            let last = format!("{} …", lines[3]);
                            lines[3] = fit_text(&last, width - 2.5, size, false);
                        }
                        lines
                    }
                })
                .collect();
            let line_count = cell_lines.iter().map(Vec::len).max().unwrap_or(1).max(1);
            let line_step = row_height - 0.4;
            let full_height = row_height + (line_count - 1) as f64 * line_step;
            if self.y - full_height < BODY_BOTTOM {
                self.ensure(f64::MAX);
                draw_header(self);
            }
            let top = self.y;
            if index % 2 == 1 {
                self.rect(SIDE, top - full_height, available, full_height, STRIPE);
            }
            let mut x = SIDE;
            for (column, width) in widths.iter().enumerate() {
                if let Some(share) = table
                    .tints
                    .get(index)
                    .and_then(|tints| tints.get(column))
                    .copied()
                    .flatten()
                {
                    self.rect(
                        x + 0.5,
                        top - row_height + 0.5,
                        (width - 1.0) * share,
                        row_height - 1.0,
                        TINT,
                    );
                }
                let color = if table.muted.get(index).copied().unwrap_or(false) {
                    MUTED
                } else {
                    INK
                };
                for (line_index, cell) in cell_lines[column].iter().enumerate() {
                    let y = top - row_height + 1.25 - line_index as f64 * line_step;
                    if table.numeric.get(column).copied().unwrap_or(false) {
                        self.text_right(x + width - 1.5, y, size, false, color, cell);
                    } else {
                        self.text(x + 1.5, y, size, false, color, cell);
                    }
                }
                x += width;
            }
            self.y = top - full_height;
        }
        let right = SIDE + available;
        self.hline(SIDE, right, self.y, 0.4, RULE);
        self.y -= 4.0;
    }

    fn chart(&mut self, scene: &crate::calc::chart::Scene) {
        let height = 90.0;
        self.ensure(height + 4.0);
        let width = self.width();
        let bottom = self.y - height;
        for shape in pdf_chart::layout(scene, SIDE, bottom, width, height) {
            self.op(Op::Shape(shape));
        }
        self.y = bottom - 4.0;
    }

    /// Render document blocks with the layout's styling.
    fn blocks(&mut self, blocks: &[Block]) {
        for block in blocks {
            match block {
                Block::CoverHead(head) => {
                    self.title(&head.title, &head.subtitle);
                    self.addresses(&head.addresses);
                    let mut basis: Vec<(String, String)> = head
                        .checks
                        .iter()
                        .filter_map(|spans| ticked_statement(spans))
                        .collect();
                    basis.extend(
                        head.fields
                            .iter()
                            .map(|figure| (figure.label.clone(), figure.value_with_unit())),
                    );
                    basis.extend(head.meta.iter().cloned());
                    // The check rows, the cover fields and the meta grid repeat a few labels
                    // ("System type"); print each label once.
                    let mut seen = std::collections::BTreeSet::new();
                    basis.retain(|(label, _)| seen.insert(label.trim().to_lowercase()));
                    self.heading(t("exp.pdf.design_basis"));
                    self.key_values(&basis, 2);
                }
                Block::Heading(text) => self.heading(text),
                Block::Figures(figures) => {
                    let rows: Vec<(String, String)> = figures
                        .iter()
                        .map(|figure| (figure.label.clone(), figure.value_with_unit()))
                        .collect();
                    let columns = if rows.len() > 4 { 2 } else { 1 };
                    self.key_values(&rows, columns);
                }
                Block::Plain(rows) => self.key_values(rows, if rows.len() > 4 { 2 } else { 1 }),
                Block::Note(text) => self.paragraph(text, MUTED),
                Block::Text(text) => self.paragraph(text, INK),
                Block::Verdict { state, text } => self.verdict(*state, text),
                Block::Table(table) => self.table(&PrintTable::from_doc(None, table)),
            }
        }
    }

    // --- output -----------------------------------------------------------------------------

    fn finish(self, title: &str) -> Result<Vec<u8>, ExportFormatError> {
        let error = |error: printpdf::Error| ExportFormatError::Pdf(error.to_string());
        let total = self.pages.len().max(1);
        let size_of = |page: &Page| if page.landscape { LANDSCAPE } else { PORTRAIT };
        let first = self.pages.first();
        let (w, h) = first.map(size_of).unwrap_or(PORTRAIT);
        let (document, page_index, layer_index) =
            PdfDocument::new(title, Mm(w as f32), Mm(h as f32), "Layer 1");
        let regular = document
            .add_builtin_font(BuiltinFont::Helvetica)
            .map_err(error)?;
        let bold = document
            .add_builtin_font(BuiltinFont::HelveticaBold)
            .map_err(error)?;
        let mut targets = vec![(page_index, layer_index)];
        for page in self.pages.iter().skip(1) {
            let (w, h) = size_of(page);
            targets.push(document.add_page(Mm(w as f32), Mm(h as f32), "Layer 1"));
        }
        for (number, (page, (page_index, layer_index))) in
            self.pages.iter().zip(targets).enumerate()
        {
            let layer = document.get_page(page_index).get_layer(layer_index);
            let (w, h) = size_of(page);
            let mut ops: Vec<&Op> = Vec::new();
            let frame = frame_ops(
                page,
                (w, h),
                &self.project_line,
                &self.footer_left,
                self.first_number as usize + number,
                self.first_number as usize + total - 1,
            );
            ops.extend(frame.iter());
            ops.extend(page.ops.iter());
            for op in ops {
                emit(&layer, op, &regular, &bold);
            }
        }
        let bytes = document.save_to_bytes().map_err(error)?;
        retag_ocg_creator(bytes)
    }
}

/// Replace the fixed optional-content-group creator stamped by `printpdf`.
///
/// printpdf 0.7.0 writes `Adobe Illustrator 14.0` into the `/CreatorInfo`
/// dictionary of the optional-content group it creates for every layer. The
/// document is ours, so stamp our own program name instead of another
/// product's.
fn retag_ocg_creator(bytes: Vec<u8>) -> Result<Vec<u8>, ExportFormatError> {
    let error = |error: printpdf::lopdf::Error| ExportFormatError::Pdf(error.to_string());
    let mut document = printpdf::lopdf::Document::load_mem(&bytes).map_err(error)?;
    for object in document.objects.values_mut() {
        let printpdf::lopdf::Object::Dictionary(dictionary) = object else {
            continue;
        };
        let Ok(printpdf::lopdf::Object::Dictionary(info)) = dictionary.get_mut(b"CreatorInfo")
        else {
            continue;
        };
        info.set(
            "Creator",
            printpdf::lopdf::Object::string_literal("Open Sprink"),
        );
    }
    let mut out = Vec::new();
    document
        .save_to(&mut out)
        .map_err(|e| ExportFormatError::Pdf(e.to_string()))?;
    Ok(out)
}

/// Header band and footer of one page.
fn frame_ops(
    page: &Page,
    (w, h): (f64, f64),
    project_line: &str,
    footer_left: &str,
    number: usize,
    last: usize,
) -> Vec<Op> {
    let mut ops = Vec::new();
    let right = w - SIDE;
    ops.push(Op::Text {
        x: SIDE,
        y: h - 12.0,
        size: 9.5,
        bold: true,
        color: ACCENT,
        text: page.section.clone(),
    });
    let project = fit_text(project_line, w * 0.55, 8.0, false);
    ops.push(Op::Text {
        x: right - text_width(&project, 8.0, false),
        y: h - 12.0,
        size: 8.0,
        bold: false,
        color: MUTED,
        text: project,
    });
    ops.push(Op::Line {
        x1: SIDE,
        y1: h - 14.5,
        x2: right,
        y2: h - 14.5,
        width_pt: 0.8,
        color: ACCENT,
    });
    ops.push(Op::Line {
        x1: SIDE,
        y1: 12.5,
        x2: right,
        y2: 12.5,
        width_pt: 0.4,
        color: RULE,
    });
    ops.push(Op::Text {
        x: SIDE,
        y: 8.5,
        size: 7.0,
        bold: false,
        color: MUTED,
        text: footer_left.to_string(),
    });
    let page_text = crate::i18n::tf(
        "exp.pdf.page_of",
        &[("page", &number.to_string()), ("total", &last.to_string())],
    );
    ops.push(Op::Text {
        x: right - text_width(&page_text, 7.0, false),
        y: 8.5,
        size: 7.0,
        bold: false,
        color: MUTED,
        text: page_text,
    });
    ops
}

fn emit(
    layer: &printpdf::PdfLayerReference,
    op: &Op,
    regular: &printpdf::IndirectFontRef,
    bold: &printpdf::IndirectFontRef,
) {
    let color = |(r, g, b): Rgb| printpdf::Color::Rgb(printpdf::Rgb::new(r, g, b, None));
    let point = |x: f64, y: f64| (printpdf::Point::new(Mm(x as f32), Mm(y as f32)), false);
    match op {
        Op::Text {
            x,
            y,
            size,
            bold: is_bold,
            color: ink,
            text,
        } => {
            layer.set_fill_color(color(*ink));
            layer.use_text(
                pdf_safe(text),
                *size,
                Mm(*x as f32),
                Mm(*y as f32),
                if *is_bold { bold } else { regular },
            );
        }
        Op::Rect { x, y, w, h, fill } => {
            if *w <= 0.0 || *h <= 0.0 {
                return;
            }
            layer.set_fill_color(color(*fill));
            layer.add_polygon(printpdf::Polygon {
                rings: vec![vec![
                    point(*x, *y),
                    point(x + w, *y),
                    point(x + w, y + h),
                    point(*x, y + h),
                ]],
                mode: printpdf::path::PaintMode::Fill,
                winding_order: printpdf::path::WindingOrder::NonZero,
            });
        }
        Op::Line {
            x1,
            y1,
            x2,
            y2,
            width_pt,
            color: stroke,
        } => {
            layer.set_outline_color(color(*stroke));
            layer.set_outline_thickness(*width_pt);
            layer.add_line(printpdf::Line {
                points: vec![point(*x1, *y1), point(*x2, *y2)],
                is_closed: false,
            });
        }
        Op::Shape(shape) => emit_shape(layer, shape, regular),
    }
}

fn emit_shape(
    layer: &printpdf::PdfLayerReference,
    shape: &ChartShape,
    font: &printpdf::IndirectFontRef,
) {
    let point = |(x, y): (f64, f64)| (printpdf::Point::new(Mm(x as f32), Mm(y as f32)), false);
    let color =
        |(r, g, b): (f32, f32, f32)| printpdf::Color::Rgb(printpdf::Rgb::new(r, g, b, None));
    match shape {
        ChartShape::Line {
            points,
            color: stroke,
            width_pt,
            dashed,
        } => {
            layer.set_outline_color(color(*stroke));
            layer.set_outline_thickness(*width_pt);
            layer.set_line_dash_pattern(if *dashed {
                printpdf::LineDashPattern {
                    dash_1: Some(3),
                    gap_1: Some(2),
                    ..printpdf::LineDashPattern::default()
                }
            } else {
                printpdf::LineDashPattern::default()
            });
            layer.add_line(printpdf::Line {
                points: points.iter().copied().map(point).collect(),
                is_closed: false,
            });
            layer.set_line_dash_pattern(printpdf::LineDashPattern::default());
        }
        ChartShape::Fill {
            points,
            color: fill,
        } => {
            layer.set_fill_color(color(*fill));
            layer.add_polygon(printpdf::Polygon {
                rings: vec![points.iter().copied().map(point).collect()],
                mode: printpdf::path::PaintMode::Fill,
                winding_order: printpdf::path::WindingOrder::NonZero,
            });
        }
        ChartShape::Text {
            x,
            y,
            text,
            size_pt,
            color: ink,
        } => {
            layer.set_fill_color(color(*ink));
            layer.use_text(pdf_safe(text), *size_pt, Mm(*x as f32), Mm(*y as f32), font);
        }
    }
}

// --- tables -----------------------------------------------------------------------------------

/// A table ready to print: plain cell text, the numeric columns, optional tints (0…1) and
/// muted rows (the sprinkler rows of the pressure-loss table).
struct PrintTable {
    title: Option<String>,
    headers: Vec<String>,
    rows: Vec<Vec<String>>,
    numeric: Vec<bool>,
    tints: Vec<Vec<Option<f64>>>,
    muted: Vec<bool>,
}

impl PrintTable {
    fn from_doc(title: Option<String>, table: &Table) -> Self {
        let columns = table.headers.len();
        let numeric = (0..columns)
            .map(|column| {
                table.rows.iter().any(|row| {
                    row.cells
                        .get(column)
                        .is_some_and(|cell| cell.class == Some("num"))
                })
            })
            .collect();
        Self {
            title,
            headers: table.headers.clone(),
            rows: table
                .rows
                .iter()
                .map(|row| row.cells.iter().map(|cell| cell.joined()).collect())
                .collect(),
            numeric,
            tints: table
                .rows
                .iter()
                .map(|row| {
                    row.cells
                        .iter()
                        .map(|cell| {
                            cell.share
                                .filter(|share| share.is_finite() && *share > 0.0)
                                .map(|share| share.min(1.0))
                        })
                        .collect()
                })
                .collect(),
            muted: table
                .rows
                .iter()
                .map(|row| row.class.as_deref() == Some("sprinkler-row"))
                .collect(),
        }
    }

    /// Only the given columns, in that order.
    fn select(&self, columns: &[usize]) -> Self {
        let pick = |row: &Vec<String>| -> Vec<String> {
            columns
                .iter()
                .map(|&column| row.get(column).cloned().unwrap_or_default())
                .collect()
        };
        Self {
            title: self.title.clone(),
            headers: pick(&self.headers),
            rows: self.rows.iter().map(pick).collect(),
            numeric: columns
                .iter()
                .map(|&column| self.numeric.get(column).copied().unwrap_or(false))
                .collect(),
            tints: self
                .tints
                .iter()
                .map(|row| {
                    columns
                        .iter()
                        .map(|&column| row.get(column).copied().flatten())
                        .collect()
                })
                .collect(),
            muted: self.muted.clone(),
        }
    }

    /// A long narrow table (the node list: number, elevation, pressure) printed as two or three
    /// side-by-side groups, so it does not run down several nearly empty pages.
    fn folded(self, landscape: bool) -> Self {
        let columns = self.headers.len();
        if columns == 0 || columns > 3 || self.rows.len() <= 24 {
            return self;
        }
        let groups = if landscape { 4 } else { 3 };
        let groups = groups.min(self.rows.len().div_ceil(12)).max(1);
        let rows = self.rows.len().div_ceil(groups);
        let cell = |index: usize, column: usize| -> String {
            self.rows
                .get(index)
                .and_then(|row| row.get(column))
                .cloned()
                .unwrap_or_default()
        };
        Self {
            title: self.title.clone(),
            headers: (0..groups).flat_map(|_| self.headers.clone()).collect(),
            rows: (0..rows)
                .map(|row| {
                    (0..groups)
                        .flat_map(|group| (0..columns).map(move |column| (group, column)))
                        .map(|(group, column)| cell(group * rows + row, column))
                        .collect()
                })
                .collect(),
            numeric: (0..groups).flat_map(|_| self.numeric.clone()).collect(),
            tints: Vec::new(),
            muted: Vec::new(),
        }
    }

    /// Leave out the columns no row fills (blank or "–"); the first column always stays.
    fn without_empty_columns(&self) -> Self {
        let keep: Vec<usize> = (0..self.headers.len())
            .filter(|&column| {
                column == 0
                    || self.rows.is_empty()
                    || self
                        .rows
                        .iter()
                        .any(|row| row.get(column).is_some_and(|cell| !is_blank(cell)))
            })
            .collect();
        self.select(&keep)
    }
}

// --- layouts ----------------------------------------------------------------------------------

/// Columns of the compact pipe table, as indices into the pressure-loss table: designation,
/// start node, end node, pipe flow, DN, length, total loss, end pressure, velocity.
const COMPACT_PIPE_COLUMNS: [usize; 9] = [0, 1, 2, 6, 7, 8, 13, 14, 15];

/// The PDF report in `layout`.
pub fn render(
    project: &Project,
    meta: &ReportMeta,
    layout: Layout,
) -> Result<Vec<u8>, ExportFormatError> {
    use crate::calc::report_pages::{page_plan, DiagramLabels, PageKind, ReportOptions};

    let options = ReportOptions::from_project(project);
    let pipe_doc = crate::calc::export::pressure_loss_table(project);
    let pipes = PrintTable::from_doc(None, &pipe_doc);
    let plan = page_plan(project, &options, pipes.rows.len());
    let first_number = plan.first().map(|page| page.number).unwrap_or(1);
    let mut doc = Doc::new(project_line(project, meta), footer_line(meta), first_number);
    let units = crate::units::current();

    match layout {
        Layout::Classic => {
            doc.new_page(false, t("exp.pages.cover"));
            doc.blocks(&crate::calc::export::cover_blocks(project, meta));
            doc.new_page(true, t("exp.pages.table"));
            doc.table(&pipes);
            doc.blocks(&crate::calc::export::detail_blocks(project));
            for page in &plan {
                let (section, table) = match page.kind {
                    PageKind::EquivalentLengths => (
                        t("exp.pages.equivalent"),
                        crate::calc::export_formats::equivalent_length_table(project),
                    ),
                    PageKind::Fittings => (
                        t("exp.pages.fittings"),
                        crate::calc::export_formats::fitting_table(project),
                    ),
                    PageKind::PipeLengths => (
                        t("exp.pages.pipe_lengths"),
                        crate::calc::export_formats::pipe_lengths_table(project),
                    ),
                    PageKind::PipeList => (
                        t("exp.pages.pipe_lists"),
                        crate::calc::export_formats::pipe_list_table(project),
                    ),
                    _ => continue,
                };
                let landscape = table.headers.len() > 8;
                doc.new_page(landscape, section);
                doc.table(&PrintTable::plain(&table));
            }
        }
        Layout::Compact => {
            doc.new_page(false, t("exp.pdf.summary"));
            compact_cover(&mut doc, project, meta);
            doc.new_page(false, t("exp.pages.table"));
            let mut compact = pipes.select(&COMPACT_PIPE_COLUMNS);
            // The compact table lists pipes only; the sprinkler figures have their own table.
            let keep: Vec<bool> = compact.muted.iter().map(|muted| !muted).collect();
            compact.rows = filter(&compact.rows, &keep);
            compact.tints = filter(&compact.tints, &keep);
            compact.muted = filter(&compact.muted, &keep);
            compact.title = Some(t("exp.pdf.pipes").to_string());
            doc.table(&compact);
            // The compact report lists the sprinklers that discharge in this run.
            doc.heading(t("exp.h2.sprinklers"));
            let mut sprinklers =
                PrintTable::from_doc(None, &crate::calc::export::sprinkler_table(project));
            let flow_column = sprinklers
                .headers
                .iter()
                .position(|header| split_header(header).0 == t("exp.th.flow"));
            if let Some(column) = flow_column {
                let keep: Vec<bool> = sprinklers
                    .rows
                    .iter()
                    .map(|row| row.get(column).is_some_and(|cell| !is_blank(cell)))
                    .collect();
                if keep.iter().any(|keep| *keep) {
                    sprinklers.rows = filter(&sprinklers.rows, &keep);
                    sprinklers.tints = filter(&sprinklers.tints, &keep);
                    sprinklers.muted = filter(&sprinklers.muted, &keep);
                }
            }
            doc.table(&sprinklers);
            doc.heading(t("exp.h2.warnings"));
            let warnings = crate::calc::export_formats::warning_lines(project);
            if warnings.is_empty() {
                doc.paragraph(t("exp.no_warnings"), MUTED);
            } else {
                for warning in warnings {
                    doc.paragraph(&format!("• {warning}"), INK);
                }
            }
        }
    }

    // The supply/pump diagram, when the plan has it (both layouts).
    if plan.iter().any(|page| page.kind == PageKind::Diagram) {
        let chart = crate::calc::export::curve_chart(project, meta, units);
        let labels = DiagramLabels::from_project(project, meta);
        doc.new_page(false, t("exp.pages.diagram"));
        doc.heading(t("fmt.supply_and_system_curve"));
        let rows: Vec<(String, String)> = labels
            .rows(units)
            .into_iter()
            .map(|row| {
                let value = format!("{} {}", row.value, row.unit).trim().to_string();
                (row.label, value)
            })
            .collect();
        doc.key_values(&rows, 2);
        if !(chart.series.is_empty() && chart.required.is_empty() && chart.operating.is_empty()) {
            doc.chart(&crate::calc::chart::scene(&chart, units));
        }
        let footer = labels
            .footer(units)
            .iter()
            .map(|(label, value)| format!("{label} = {value}"))
            .collect::<Vec<_>>()
            .join("   ");
        doc.paragraph(&footer, MUTED);
    }
    doc.finish(t("fmt.hydraulic_calculation_report"))
}

impl PrintTable {
    fn plain(table: &crate::calc::export_formats::ReportTable) -> Self {
        let numeric = (0..table.headers.len())
            .map(|column| {
                let filled: Vec<&String> = table
                    .rows
                    .iter()
                    .filter_map(|row| row.get(column))
                    .filter(|cell| !is_blank(cell))
                    .collect();
                !filled.is_empty() && filled.iter().all(|cell| looks_numeric(cell))
            })
            .collect();
        Self {
            title: Some(table.title.clone()),
            headers: table.headers.clone(),
            rows: table.rows.clone(),
            numeric,
            tints: Vec::new(),
            muted: Vec::new(),
        }
    }
}

fn filter<T: Clone>(items: &[T], keep: &[bool]) -> Vec<T> {
    items
        .iter()
        .zip(keep.iter().chain(std::iter::repeat(&true)))
        .filter(|(_, keep)| **keep)
        .map(|(item, _)| item.clone())
        .collect()
}

/// The compact cover: title, project, verdict and the summary sections as key/value grids.
fn compact_cover(doc: &mut Doc, project: &Project, meta: &ReportMeta) {
    use crate::calc::export_formats::{summary_sections, SummaryKind};
    let subject = project_subject(project);
    doc.title(
        t("fmt.hydraulic_calculation_report"),
        &[subject, meta.drawing_file.clone()]
            .into_iter()
            .filter(|part| !part.trim().is_empty())
            .collect::<Vec<_>>()
            .join("  ·  "),
    );
    for block in crate::calc::export::cover_blocks(project, meta) {
        if let Block::Verdict { state, text } = block {
            doc.verdict(state, &text);
            break;
        }
    }
    for section in summary_sections(project, meta) {
        let heading = match section.kind {
            SummaryKind::Project => t("rw.card.project"),
            SummaryKind::Result => t("rw.card.result"),
            SummaryKind::Network => t("rw.card.network"),
            SummaryKind::SupplyPoints => t("rw.card.supply"),
            SummaryKind::DesignArea => t("rw.card.design_area"),
            SummaryKind::Worst => t("rw.card.worst"),
            SummaryKind::Foam => t("rw.card.foam"),
            SummaryKind::Pumps => t("rw.card.pumps"),
            SummaryKind::About => continue,
        };
        doc.heading(heading);
        let columns = if section.rows.len() > 2 { 2 } else { 1 };
        doc.key_values(&section.rows, columns);
    }
}

fn project_subject(project: &Project) -> String {
    let header = &project.header;
    if !header.object_name.trim().is_empty() {
        header.object_name.trim().to_string()
    } else {
        header.project_number.trim().to_string()
    }
}

fn project_line(project: &Project, meta: &ReportMeta) -> String {
    [project_subject(project), meta.drawing_file.clone()]
        .into_iter()
        .filter(|part| !part.trim().is_empty())
        .collect::<Vec<_>>()
        .join("  ·  ")
}

fn footer_line(meta: &ReportMeta) -> String {
    let program = format!(
        "Open Sprink {}  ·  {}",
        env!("CARGO_PKG_VERSION"),
        crate::i18n::t("exp.footer_notice")
    );
    if meta.generated_at.trim().is_empty() {
        program
    } else {
        format!("{program}  ·  {}", meta.generated_at)
    }
}

/// "System type: Wet system" from a cover check row: its label and the ticked options.
fn ticked_statement(spans: &[String]) -> Option<(String, String)> {
    let mut label = String::new();
    let mut ticked = Vec::new();
    for span in spans {
        let span = span.trim();
        if let Some(rest) = span.strip_prefix('☒') {
            ticked.push(rest.trim().to_string());
        } else if span.starts_with('☐') {
        } else if label.is_empty() {
            // "Effective area: ☒ most favourable" carries its label inline.
            match span.split_once('☒') {
                Some((head, rest)) => {
                    label = head.trim().trim_end_matches(':').to_string();
                    ticked.push(rest.trim().to_string());
                }
                None => {
                    label = span
                        .split_once('☐')
                        .map_or(span, |(head, _)| head)
                        .trim()
                        .trim_end_matches(':')
                        .to_string();
                }
            }
        }
    }
    (!label.is_empty() && !ticked.is_empty()).then(|| (label, ticked.join(", ")))
}

// --- text helpers -------------------------------------------------------------------------------

fn state_color(state: State) -> Rgb {
    match state {
        State::Ok => OK,
        State::Bad => BAD,
        State::Unknown => UNKNOWN,
    }
}

/// A very light version of `color` for a panel background.
fn tint_of((r, g, b): Rgb) -> Rgb {
    (0.92 + r * 0.08, 0.92 + g * 0.08, 0.92 + b * 0.08)
}

fn is_blank(value: &str) -> bool {
    let value = value.trim();
    value.is_empty() || value == "–" || value == "-"
}

fn looks_numeric(value: &str) -> bool {
    let value = value.trim();
    value
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_digit() || c == '-' || c == '+' || c == '−')
        && value
            .chars()
            .all(|c| c.is_ascii_digit() || ".,-+−% ".contains(c))
}

/// `Flow (l/min)` → (`Flow`, `l/min`); a header without a unit keeps an empty unit.
fn split_header(header: &str) -> (String, String) {
    let header = header.trim();
    if let Some(open) = header.rfind(" (") {
        if header.ends_with(')') {
            return (
                header[..open].trim().to_string(),
                header[open + 2..header.len() - 1].trim().to_string(),
            );
        }
    }
    (header.to_string(), String::new())
}

/// Helvetica glyph widths (1/1000 em) for ASCII 32…126, from the standard AFM metrics.
const HELVETICA: [u16; 95] = [
    278, 278, 355, 556, 556, 889, 667, 191, 333, 333, 389, 584, 278, 333, 278, 278, 556, 556, 556,
    556, 556, 556, 556, 556, 556, 556, 278, 278, 584, 584, 584, 556, 1015, 667, 667, 722, 722, 667,
    611, 778, 722, 278, 500, 667, 556, 833, 722, 778, 667, 778, 722, 667, 611, 722, 667, 944, 667,
    667, 611, 278, 278, 278, 469, 556, 333, 556, 556, 500, 556, 556, 278, 556, 556, 222, 222, 500,
    222, 833, 556, 556, 556, 556, 333, 500, 278, 556, 500, 722, 500, 500, 500, 334, 260, 334, 584,
];

/// Helvetica-Bold glyph widths (1/1000 em) for ASCII 32…126.
const HELVETICA_BOLD: [u16; 95] = [
    278, 333, 474, 556, 556, 889, 722, 238, 333, 333, 389, 584, 278, 333, 278, 278, 556, 556, 556,
    556, 556, 556, 556, 556, 556, 556, 333, 333, 584, 584, 584, 611, 975, 722, 722, 722, 722, 667,
    611, 778, 722, 278, 556, 722, 611, 833, 722, 778, 667, 778, 722, 667, 611, 722, 667, 944, 667,
    667, 611, 333, 278, 333, 584, 556, 333, 556, 611, 556, 611, 556, 333, 611, 611, 278, 278, 556,
    278, 889, 611, 611, 611, 611, 389, 556, 333, 611, 556, 778, 556, 556, 500, 389, 280, 389, 584,
];

/// Printed width of `text` in mm.
fn text_width(text: &str, size: f32, bold: bool) -> f64 {
    let table = if bold { &HELVETICA_BOLD } else { &HELVETICA };
    let units: u32 = pdf_safe(text)
        .chars()
        .map(|c| {
            let code = c as u32;
            if (32..127).contains(&code) {
                u32::from(table[(code - 32) as usize])
            } else {
                556
            }
        })
        .sum();
    f64::from(units) / 1000.0 * f64::from(size) * 0.352_78
}

/// `text` shortened with "…" to fit `width` mm.
fn fit_text(text: &str, width: f64, size: f32, bold: bool) -> String {
    if text_width(text, size, bold) <= width {
        return text.to_string();
    }
    let mut out: String = text.to_string();
    while !out.is_empty() && text_width(&format!("{out}…"), size, bold) > width {
        out.pop();
    }
    format!("{}…", out.trim_end())
}

/// Word-wrap `text` to lines no wider than `width` mm.
fn wrap(text: &str, width: f64, size: f32, bold: bool) -> Vec<String> {
    let mut lines = Vec::new();
    let mut current = String::new();
    for word in text.split_whitespace() {
        let candidate = if current.is_empty() {
            word.to_string()
        } else {
            format!("{current} {word}")
        };
        if text_width(&candidate, size, bold) <= width || current.is_empty() {
            current = candidate;
        } else {
            lines.push(std::mem::replace(&mut current, word.to_string()));
        }
    }
    if !current.is_empty() {
        lines.push(current);
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

/// Text the built-in Helvetica (WinAnsi) can print.
fn pdf_safe(text: &str) -> String {
    crate::calc::export_formats::pdf_safe_text(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headers_split_into_name_and_unit() {
        assert_eq!(
            split_header("Flow (l/min)"),
            ("Flow".to_string(), "l/min".to_string())
        );
        assert_eq!(split_header("Notes"), ("Notes".to_string(), String::new()));
    }

    #[test]
    fn check_rows_become_statements() {
        let spans = vec![
            "System type".to_string(),
            "☒ Wet system".to_string(),
            "☐ Dry system".to_string(),
        ];
        assert_eq!(
            ticked_statement(&spans),
            Some(("System type".to_string(), "Wet system".to_string()))
        );
        let inline = vec!["Effective area: ☒ most favourable".to_string()];
        assert_eq!(
            ticked_statement(&inline),
            Some(("Effective area".to_string(), "most favourable".to_string()))
        );
        assert_eq!(ticked_statement(&["☐ nothing".to_string()]), None);
    }

    #[test]
    fn widths_follow_the_glyph_metrics() {
        assert!(text_width("iiii", 10.0, false) < text_width("WWWW", 10.0, false));
        assert!(text_width("Flow", 10.0, true) > text_width("Flow", 10.0, false));
        let fitted = fit_text("A very long remark that does not fit", 20.0, 8.0, false);
        assert!(fitted.ends_with('…'));
        assert!(text_width(&fitted, 8.0, false) <= 20.0 + 1e-9);
    }

    #[test]
    fn empty_columns_are_left_out() {
        let table = PrintTable {
            title: None,
            headers: vec!["A".into(), "B".into(), "C".into()],
            rows: vec![vec!["1".into(), "–".into(), "x".into()]],
            numeric: vec![true, true, false],
            tints: Vec::new(),
            muted: Vec::new(),
        };
        let kept = table.without_empty_columns();
        assert_eq!(kept.headers, ["A", "C"]);
        assert_eq!(kept.rows, vec![vec!["1".to_string(), "x".to_string()]]);
    }
}
