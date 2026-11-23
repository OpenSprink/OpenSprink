//! Render every symbol of the standard library to one SVG sheet.
//!
//! ```text
//! cargo run -p spri-symbols --example preview -- target/symbol-preview.svg
//! ```
//!
//! The default path is `target/symbol-preview.svg` relative to the
//! directory the command runs in. Each cell shows the symbol in its nominal
//! space (pipe along +x, insertion at the red cross), the ±1 unit box and the
//! symbol id/description. This is a developer aid, not part of the plugin.

use std::fmt::Write as _;
use std::fs;

use spri_symbols::{parse_embedded, Library, LinePattern, Primitive, TextHAlign, TextVAlign};

const SCALE: f64 = 58.0;
const CELL_W: f64 = 320.0;
const CELL_H: f64 = 250.0;
const COLS: usize = 4;
const MARGIN: f64 = 24.0;
const HEADER: f64 = 66.0;

fn main() {
    let path = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "target/symbol-preview.svg".to_string());
    let symbols = parse_embedded().expect("embedded symbol JSON must parse");
    let mut standard: Vec<_> = symbols
        .iter()
        .filter(|symbol| symbol.library == Library::Standard)
        .collect();
    standard.sort_by(|a, b| a.id.cmp(&b.id));

    let rows = standard.len().div_ceil(COLS);
    let width = MARGIN * 2.0 + COLS as f64 * CELL_W;
    let height = HEADER + MARGIN + rows as f64 * CELL_H;

    let mut svg = String::new();
    writeln!(
        svg,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{width:.0}" height="{height:.0}" viewBox="0 0 {width:.0} {height:.0}" font-family="DejaVu Sans, Arial, sans-serif">"##
    )
    .unwrap();
    writeln!(
        svg,
        r##"<rect width="100%" height="100%" fill="#ffffff"/>"##
    )
    .unwrap();
    writeln!(
        svg,
        r##"<text x="{MARGIN:.0}" y="28" font-size="19" font-weight="bold">Standard symbol library (data/standard) — {} symbols</text>"##,
        standard.len()
    )
    .unwrap();
    writeln!(
        svg,
        r##"<text x="{MARGIN:.0}" y="48" font-size="12" fill="#555">Each cell: dashed square = ±1 unit, grey line = pipe axis (y = 0), red cross = insertion point. Symbols are drawn at 1 unit = {SCALE:.0} px.</text>"##
    )
    .unwrap();

    for (index, symbol) in standard.iter().enumerate() {
        let col = index % COLS;
        let row = index / COLS;
        let x0 = MARGIN + col as f64 * CELL_W;
        let y0 = HEADER + row as f64 * CELL_H;
        let cx = x0 + CELL_W / 2.0;
        let cy = y0 + CELL_H / 2.0 - 14.0;
        draw_cell(&mut svg, x0, y0, cx, cy, symbol);
    }

    writeln!(svg, "</svg>").unwrap();
    if let Some(parent) = std::path::Path::new(&path).parent() {
        let _ = fs::create_dir_all(parent);
    }
    fs::write(&path, svg).unwrap_or_else(|error| panic!("cannot write {path}: {error}"));
    println!("preview: {path} ({} symbols)", standard.len());
}

fn draw_cell(svg: &mut String, x0: f64, y0: f64, cx: f64, cy: f64, symbol: &spri_symbols::Symbol) {
    writeln!(
        svg,
        r##"<rect x="{x0:.1}" y="{y0:.1}" width="{CELL_W:.1}" height="{CELL_H:.1}" fill="#fbfbfb" stroke="#e2e2e2"/>"##
    )
    .unwrap();
    // ±1 unit box and the pipe axis.
    let unit = SCALE;
    writeln!(
        svg,
        r##"<rect x="{:.1}" y="{:.1}" width="{:.1}" height="{:.1}" fill="none" stroke="#d8d8d8" stroke-dasharray="3 3"/>"##,
        cx - unit,
        cy - unit,
        2.0 * unit,
        2.0 * unit
    )
    .unwrap();
    writeln!(
        svg,
        r##"<line x1="{:.1}" y1="{cy:.1}" x2="{:.1}" y2="{cy:.1}" stroke="#b9b9b9" stroke-width="1"/>"##,
        cx - 1.25 * unit,
        cx + 1.25 * unit
    )
    .unwrap();

    for primitive in &symbol.primitives {
        draw_primitive(svg, cx, cy, primitive);
    }

    // Insertion point last, so it stays visible.
    let ax = cx + symbol.attach[0] * SCALE;
    let ay = cy - symbol.attach[1] * SCALE;
    writeln!(
        svg,
        r##"<line x1="{:.1}" y1="{:.1}" x2="{:.1}" y2="{:.1}" stroke="#d32f2f" stroke-width="2"/><line x1="{:.1}" y1="{:.1}" x2="{:.1}" y2="{:.1}" stroke="#d32f2f" stroke-width="2"/>"##,
        ax - 6.0,
        ay,
        ax + 6.0,
        ay,
        ax,
        ay - 6.0,
        ax,
        ay + 6.0
    )
    .unwrap();

    // Cell caption.
    let text_y = y0 + CELL_H - 32.0;
    writeln!(
        svg,
        r##"<text x="{:.1}" y="{text_y:.1}" font-size="13" font-weight="bold" font-family="DejaVu Sans Mono, monospace" fill="#111">{}</text>"##,
        x0 + 10.0,
        escape(&symbol.id)
    )
    .unwrap();
    writeln!(
        svg,
        r##"<text x="{:.1}" y="{:.1}" font-size="10.2" fill="#444">{}</text>"##,
        x0 + 10.0,
        text_y + 18.0,
        escape(&symbol.description)
    )
    .unwrap();
}

fn draw_primitive(svg: &mut String, cx: f64, cy: f64, primitive: &Primitive) {
    let dash = match primitive.style().line_pattern {
        LinePattern::Continuous => "",
        LinePattern::Dashed => r##" stroke-dasharray="8 4""##,
        LinePattern::DashDot => r##" stroke-dasharray="10 4 2 4""##,
        LinePattern::Dotted => r##" stroke-dasharray="2 4""##,
    };
    match primitive {
        Primitive::Line { start, end, .. } => {
            let (x1, y1) = point(cx, cy, *start);
            let (x2, y2) = point(cx, cy, *end);
            writeln!(
                svg,
                r##"<line x1="{x1:.2}" y1="{y1:.2}" x2="{x2:.2}" y2="{y2:.2}" stroke="#111" stroke-width="2"{dash}/>"##
            )
            .unwrap();
        }
        Primitive::Polyline { points, closed, .. } => {
            if points.is_empty() {
                return;
            }
            let tag = if *closed { "polygon" } else { "polyline" };
            let list = points
                .iter()
                .map(|point_| {
                    let (x, y) = point(cx, cy, *point_);
                    format!("{x:.2},{y:.2}")
                })
                .collect::<Vec<_>>()
                .join(" ");
            writeln!(
                svg,
                r##"<{tag} points="{list}" fill="none" stroke="#111" stroke-width="2"{dash}/>"##
            )
            .unwrap();
        }
        Primitive::Circle {
            center,
            radius,
            filled,
            ..
        } => {
            let (x, y) = point(cx, cy, *center);
            writeln!(
                svg,
                r##"<circle cx="{x:.2}" cy="{y:.2}" r="{:.2}" fill="{}" stroke="#111" stroke-width="2"{dash}/>"##,
                radius * SCALE,
                if *filled { "#111" } else { "none" }
            )
            .unwrap();
        }
        Primitive::Arc {
            center,
            radius,
            start_deg,
            end_deg,
            filled,
            ..
        } => {
            let sweep = (end_deg - start_deg).rem_euclid(360.0);
            let sweep = if sweep.abs() < 1e-9 { 360.0 } else { sweep };
            let (sx, sy) = point(cx, cy, arc_point(*center, *radius, *start_deg));
            let (ex, ey) = point(cx, cy, arc_point(*center, *radius, *end_deg));
            let large = u8::from(sweep > 180.0);
            // Our angles are counter-clockwise in symbol space; the y flip makes the
            // same sweep negative in SVG's y-down coordinates.
            let fill = if *filled { "#111" } else { "none" };
            writeln!(
                svg,
                r##"<path d="M {sx:.2} {sy:.2} A {r:.2} {r:.2} 0 {large} 0 {ex:.2} {ey:.2}{close}" fill="{fill}" stroke="#111" stroke-width="2"{dash}/>"##,
                r = radius * SCALE,
                close = if *filled { " Z" } else { "" }
            )
            .unwrap();
        }
        Primitive::Solid { points, .. } => {
            if points.is_empty() {
                return;
            }
            let list = points
                .iter()
                .map(|point_| {
                    let (x, y) = point(cx, cy, *point_);
                    format!("{x:.2},{y:.2}")
                })
                .collect::<Vec<_>>()
                .join(" ");
            writeln!(
                svg,
                r##"<polygon points="{list}" fill="#111" stroke="#111" stroke-width="2"/>"##
            )
            .unwrap();
        }
        Primitive::Text {
            text,
            at,
            height,
            h_align,
            v_align,
            weight,
            ..
        } => {
            let (x, y) = point(cx, cy, *at);
            let anchor = match h_align {
                TextHAlign::Left => "start",
                TextHAlign::Center => "middle",
                TextHAlign::Right => "end",
            };
            let baseline = match v_align {
                TextVAlign::Baseline => "auto",
                TextVAlign::Bottom => "auto",
                TextVAlign::Middle => "central",
                TextVAlign::Top => "hanging",
            };
            let weight = if matches!(weight, spri_symbols::TextWeight::Bold) {
                "bold"
            } else {
                "normal"
            };
            writeln!(
                svg,
                r##"<text x="{x:.2}" y="{y:.2}" font-size="{:.2}" text-anchor="{anchor}" dominant-baseline="{baseline}" font-weight="{weight}" fill="#111">{}</text>"##,
                height * SCALE,
                escape(text)
            )
            .unwrap();
        }
    }
}

fn point(cx: f64, cy: f64, point: [f64; 2]) -> (f64, f64) {
    (cx + point[0] * SCALE, cy - point[1] * SCALE)
}

fn arc_point(center: [f64; 2], radius: f64, angle_deg: f64) -> [f64; 2] {
    let angle = angle_deg.to_radians();
    [
        center[0] + radius * angle.cos(),
        center[1] + radius * angle.sin(),
    ]
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}
