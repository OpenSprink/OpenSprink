//! The report as a document model: built once from the stored
//! results, rendered by the HTML report, the PDF and the results window.
//!
//! A [`Block`] holds **plain text** (never markup); a writer only serialises
//! it: [`render_html`] escapes and writes the report markup, the PDF writer
//! (`export_formats`) draws tables and text, the results window maps blocks
//! onto cards. No writer computes, formats, orders or labels a figure itself,
//! so the outputs cannot drift apart again.

use std::fmt::Write as _;

/// A key/value row: label, value and its unit (empty for text values).
#[derive(Debug, Clone, PartialEq)]
pub struct Figure {
    pub label: String,
    pub value: String,
    pub unit: String,
}

impl Figure {
    pub fn new(
        label: impl Into<String>,
        value: impl Into<String>,
        unit: impl Into<String>,
    ) -> Self {
        Self {
            label: label.into(),
            value: value.into(),
            unit: unit.into(),
        }
    }

    /// `value unit` as one text (the PDF and window cell).
    pub fn value_with_unit(&self) -> String {
        if self.unit.is_empty() {
            self.value.clone()
        } else {
            format!("{} {}", self.value, self.unit)
        }
    }
}

/// One table cell: its lines (joined by a line break) and an optional class
/// (`num` right-aligns, `ok`/`bad`/`unknown` colour a state).
#[derive(Debug, Clone, PartialEq)]
pub struct Cell {
    pub lines: Vec<String>,
    pub class: Option<&'static str>,
    /// Columns the cell spans (1 = a normal cell).
    pub span: usize,
    /// Share of the column's largest value (0…1), drawn as a tint behind the value
    /// ("percentage" report colouring); `None` = no tint.
    pub share: Option<f64>,
}

impl Cell {
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            lines: vec![text.into()],
            class: None,
            span: 1,
            share: None,
        }
    }

    pub fn num(text: impl Into<String>) -> Self {
        Self {
            lines: vec![text.into()],
            class: Some("num"),
            span: 1,
            share: None,
        }
    }

    pub fn with_class(text: impl Into<String>, class: &'static str) -> Self {
        Self {
            lines: vec![text.into()],
            class: Some(class),
            span: 1,
            share: None,
        }
    }

    /// A message cell across `columns` columns (an empty table's note).
    pub fn spanning(text: impl Into<String>, columns: usize) -> Self {
        Self {
            lines: vec![text.into()],
            class: None,
            span: columns,
            share: None,
        }
    }

    /// The cell as one line of text (PDF, window).
    pub fn joined(&self) -> String {
        self.lines.join(" / ")
    }
}

/// One table row with an optional row class.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub class: Option<String>,
    pub cells: Vec<Cell>,
}

impl Row {
    pub fn new(cells: Vec<Cell>) -> Self {
        Self { class: None, cells }
    }
}

/// A table with a header row.
#[derive(Debug, Clone, PartialEq)]
pub struct Table {
    pub headers: Vec<String>,
    pub rows: Vec<Row>,
}

/// Verdict state of a [`Block::Verdict`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Ok,
    Bad,
    Unknown,
}

impl State {
    pub fn class(self) -> &'static str {
        match self {
            State::Ok => "ok",
            State::Bad => "bad",
            State::Unknown => "unknown",
        }
    }
}

/// The cover head: title, address blocks, check rows, cover fields and the
/// project meta grid (SpriKpf.FRP).
#[derive(Debug, Clone, PartialEq)]
pub struct CoverHead {
    pub title: String,
    pub subtitle: String,
    /// `(heading, lines)` per address block (installer, client).
    pub addresses: Vec<(String, Vec<String>)>,
    /// Check rows; each is a list of spans that already carry their `☒`/`☐`.
    pub checks: Vec<Vec<String>>,
    pub fields: Vec<Figure>,
    /// `(label, value)` of the meta grid.
    pub meta: Vec<(String, String)>,
}

/// One block of a report page.
#[derive(Debug, Clone, PartialEq)]
pub enum Block {
    CoverHead(CoverHead),
    Heading(String),
    /// Key/value figures with units.
    Figures(Vec<Figure>),
    /// Two-column label/value rows without units (standard-check figures).
    Plain(Vec<(String, String)>),
    Note(String),
    Verdict {
        state: State,
        text: String,
    },
    Text(String),
    Table(Table),
}

/// `–` for a blank text, else the text (the report's empty-cell convention).
pub fn dash(value: &str) -> String {
    if value.trim().is_empty() {
        "–".to_string()
    } else {
        value.to_string()
    }
}

/// Order element numbers the way a reader counts: `R1.2` before `R1.10`, `S9` before `S10`.
/// Digit runs compare by value, everything else by text.
pub fn natural_cmp(left: &str, right: &str) -> std::cmp::Ordering {
    fn chunks(text: &str) -> Vec<(bool, &str)> {
        let mut out = Vec::new();
        let mut start = 0;
        let bytes = text.as_bytes();
        for index in 1..=bytes.len() {
            if index == bytes.len()
                || bytes[index].is_ascii_digit() != bytes[start].is_ascii_digit()
            {
                out.push((bytes[start].is_ascii_digit(), &text[start..index]));
                start = index;
            }
        }
        out
    }
    let (a, b) = (chunks(left), chunks(right));
    for ((a_digit, a_text), (b_digit, b_text)) in a.iter().zip(b.iter()) {
        let order = if *a_digit && *b_digit {
            let (a_trim, b_trim) = (
                a_text.trim_start_matches('0'),
                b_text.trim_start_matches('0'),
            );
            a_trim
                .len()
                .cmp(&b_trim.len())
                .then_with(|| a_trim.cmp(b_trim))
                .then_with(|| a_text.len().cmp(&b_text.len()))
        } else {
            a_text.cmp(b_text)
        };
        if order != std::cmp::Ordering::Equal {
            return order;
        }
    }
    a.len().cmp(&b.len()).then_with(|| left.cmp(right))
}

/// Escape text for HTML element content and attributes.
fn esc(value: &str) -> String {
    super::export::html_escape(value)
}

/// Write `blocks` as report HTML.
pub fn render_html(html: &mut String, blocks: &[Block]) {
    for block in blocks {
        match block {
            Block::CoverHead(head) => {
                let _ = writeln!(html, "<header>\n<h1>{}</h1>", esc(&head.title));
                let _ = writeln!(
                    html,
                    "<div class=\"subtitle\">{}</div>",
                    esc(&head.subtitle)
                );
                html.push_str("<div class=\"cover-blocks\">\n");
                for (heading, lines) in &head.addresses {
                    let _ = writeln!(
                        html,
                        "<div class=\"address-block\"><h3>{}</h3>",
                        esc(heading)
                    );
                    for line in lines {
                        let _ = writeln!(html, "<div>{}</div>", esc(line));
                    }
                    html.push_str("</div>\n");
                }
                html.push_str("</div>\n");
                for spans in &head.checks {
                    html.push_str("<div class=\"cover-checks\">");
                    for span in spans {
                        let _ = write!(html, "<span>{}</span>", esc(span));
                    }
                    html.push_str("</div>\n");
                }
                html.push_str("<table class=\"cover-fields\"><tbody>\n");
                for figure in &head.fields {
                    figure_row(html, figure);
                }
                html.push_str("</tbody></table>\n");
                html.push_str("<div class=\"meta\">\n");
                for (label, value) in &head.meta {
                    let _ = writeln!(
                        html,
                        "<div><span class=\"label\">{}</span><br>{}</div>",
                        esc(label),
                        esc(value)
                    );
                }
                html.push_str("</div>\n</header>\n");
            }
            Block::Heading(text) => {
                let _ = writeln!(html, "<h2>{}</h2>", esc(text));
            }
            Block::Figures(figures) => {
                html.push_str("<table>\n<tbody>\n");
                for figure in figures {
                    figure_row(html, figure);
                }
                html.push_str("</tbody>\n</table>\n");
            }
            Block::Plain(rows) => {
                html.push_str("<table>\n<tbody>\n");
                for (label, value) in rows {
                    let _ = writeln!(
                        html,
                        "<tr><td>{}</td><td class=\"num\">{}</td></tr>",
                        esc(label),
                        esc(value)
                    );
                }
                html.push_str("</tbody>\n</table>\n");
            }
            Block::Note(text) => {
                let _ = writeln!(html, "<p class=\"note\">{}</p>", esc(text));
            }
            Block::Verdict { state, text } => {
                let _ = writeln!(
                    html,
                    "<p class=\"verdict {}\">{}</p>",
                    state.class(),
                    esc(text)
                );
            }
            Block::Text(text) => {
                let _ = writeln!(html, "<p>{}</p>", esc(text));
            }
            Block::Table(table) => {
                html.push_str("<table>\n<thead><tr>");
                for header in &table.headers {
                    let _ = write!(html, "<th>{}</th>", esc(header));
                }
                html.push_str("</tr></thead>\n<tbody>\n");
                for row in &table.rows {
                    match &row.class {
                        Some(class) => {
                            let _ = write!(html, "<tr class=\"{}\">", esc(class));
                        }
                        None => html.push_str("<tr>"),
                    }
                    for cell in &row.cells {
                        let content = cell
                            .lines
                            .iter()
                            .map(|line| esc(line))
                            .collect::<Vec<_>>()
                            .join("<br>");
                        let span = if cell.span > 1 {
                            format!(" colspan=\"{}\"", cell.span)
                        } else {
                            String::new()
                        };
                        let tint = cell
                            .share
                            .filter(|share| share.is_finite() && *share > 0.0)
                            .map(|share| {
                                let percent = (share.min(1.0) * 100.0).round();
                                format!(
                                    " style=\"background:linear-gradient(90deg,#cfe0f5 {percent}%,transparent {percent}%)\""
                                )
                            })
                            .unwrap_or_default();
                        match cell.class {
                            Some(class) => {
                                let _ = write!(
                                    html,
                                    "<td{span}{tint} class=\"{class}\">{content}</td>"
                                );
                            }
                            None => {
                                let _ = write!(html, "<td{span}{tint}>{content}</td>");
                            }
                        }
                    }
                    html.push_str("</tr>\n");
                }
                html.push_str("</tbody>\n</table>\n");
            }
        }
    }
}

/// `<tr><th>label</th><td class="num">value unit</td></tr>`.
fn figure_row(html: &mut String, figure: &Figure) {
    let _ = writeln!(
        html,
        "<tr><th>{}</th><td class=\"num\">{} {}</td></tr>",
        esc(&figure.label),
        esc(&figure.value),
        esc(&figure.unit)
    );
}

#[cfg(test)]
mod natural_tests {
    use super::natural_cmp;

    #[test]
    fn numbers_sort_by_value() {
        let mut numbers = vec![
            "R1.10", "R1.2", "R1.1", "S10", "S9", "R2", "", "H1.20", "H1.3",
        ];
        numbers.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(
            numbers,
            ["", "H1.3", "H1.20", "R1.1", "R1.2", "R1.10", "R2", "S9", "S10"]
        );
    }
}
