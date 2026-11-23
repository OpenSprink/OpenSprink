//! The supply/system curve chart (pages C1/C3): one
//! scene, drawn as SVG (HTML report, results window) and as PDF vectors.
//!
//! [`scene`] lays the shared [`CurveChart`] data out once in a
//! [`WIDTH`]×[`HEIGHT`] box (y down, the SVG viewBox), and [`paint`] is the one
//! colour/stroke table. The SVG writer ([`svg`]) and the PDF transform
//! (`pdf_chart::layout`) only serialise that scene; neither positions or
//! colours anything itself.

use std::fmt::Write as _;

use spri_model::Project;

use super::export::{
    chart_flow_ticks, chart_ticks, curve_chart, html_escape, CurveChart, ReportMeta,
};
use crate::units::{Quantity, Units};

/// Scene width in chart units (the SVG viewBox width).
pub(crate) const WIDTH: f64 = 700.0;
/// Scene height in chart units (the SVG viewBox height).
pub(crate) const HEIGHT: f64 = 400.0;
/// Font size of every chart text, chart units.
pub(crate) const FONT_SIZE: f64 = 9.0;
/// Colour of every chart text.
pub(crate) const TEXT_COLOR: &str = "#333";
/// Font list of every chart SVG. The host's SVG renderer (usvg) maps the generic `sans-serif`
/// to Arial, which Linux desktops usually lack, and then drops every text; naming common
/// families first keeps the labels on every platform.
pub(crate) const SVG_FONTS: &str =
    "'DejaVu Sans', 'Liberation Sans', 'Noto Sans', Arial, Helvetica, sans-serif";

const LEFT: f64 = 64.0;
const RIGHT: f64 = 20.0;
const TOP: f64 = 20.0;
const BOTTOM: f64 = 44.0;

/// Horizontal anchor of a chart text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Anchor {
    Start,
    Middle,
    End,
}

/// One element of the chart, in chart units (y down).
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Item {
    /// A straight line (grid, axis, fixed supply pressure).
    Line {
        from: (f64, f64),
        to: (f64, f64),
        class: &'static str,
        title: Option<String>,
    },
    /// An open polyline (supply, pump and system curves).
    Polyline {
        points: Vec<(f64, f64)>,
        class: &'static str,
        title: String,
    },
    /// A circular marker (required duty point).
    Circle {
        center: (f64, f64),
        radius: f64,
        class: &'static str,
        title: String,
    },
    /// A square marker (operating point).
    Square {
        center: (f64, f64),
        half: f64,
        class: &'static str,
        title: String,
    },
    /// A text (tick labels, axis titles, legend).
    Text {
        at: (f64, f64),
        anchor: Anchor,
        text: String,
        class: Option<&'static str>,
    },
}

/// The laid-out chart.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Scene {
    pub items: Vec<Item>,
}

/// Stroke and fill of one chart class (hex colours, widths in chart units).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Paint {
    pub stroke: Option<&'static str>,
    pub stroke_width: f64,
    /// Dash and gap length.
    pub dash: Option<(f64, f64)>,
    pub fill: Option<&'static str>,
}

/// The one paint table of the chart. Unknown classes get no paint.
pub(crate) fn paint(class: &str) -> Paint {
    let line = |stroke, stroke_width, dash| Paint {
        stroke: Some(stroke),
        stroke_width,
        dash,
        fill: None,
    };
    let marker = |fill, stroke| Paint {
        stroke: Some(stroke),
        stroke_width: 1.0,
        dash: None,
        fill: Some(fill),
    };
    match class {
        "grid" => line("#ddd", 0.6, None),
        "axis" => line("#333", 1.0, None),
        "supply" => line("#1a7f37", 2.0, None),
        "demand" => line("#0b5cad", 1.6, Some((6.0, 3.0))),
        "pump" => line("#111", 2.0, None),
        "fixed" => line("#1a7f37", 2.0, Some((6.0, 3.0))),
        "required-point" => marker("#b42318", "#7a130c"),
        "operating-point" => marker("#6DB7ED", "#111"),
        _ => Paint {
            stroke: None,
            stroke_width: 0.0,
            dash: None,
            fill: None,
        },
    }
}

/// Lay out `chart` for the display `units`.
pub(crate) fn scene(chart: &CurveChart, units: Units) -> Scene {
    let (x_max, y_max) = (chart.x_max_l_min, chart.y_max_bar);
    let plot_width = WIDTH - LEFT - RIGHT;
    let plot_height = HEIGHT - TOP - BOTTOM;
    let exponent = chart.demand_exponent;
    // x axis scaled in Q^exp: equal divisions in Q^exp, labels in l/min.
    let sx = |flow: f64| {
        let scaled = flow.clamp(0.0, x_max).powf(exponent);
        LEFT + (scaled / x_max.powf(exponent)) * plot_width
    };
    let sy = |pressure: f64| TOP + (1.0 - (pressure.clamp(0.0, y_max) / y_max)) * plot_height;
    let text = |at, anchor, text: String| Item::Text {
        at,
        anchor,
        text,
        class: None,
    };
    let mut items = Vec::new();

    // Flow and pressure ticks are independent lists (the flow axis has as
    // many round values as fit; never zip them).
    for (flow, label) in chart_flow_ticks(units, x_max, exponent) {
        let x = sx(flow);
        items.push(Item::Line {
            from: (x, TOP),
            to: (x, TOP + plot_height),
            class: "grid",
            title: None,
        });
        items.push(text((x, HEIGHT - 26.0), Anchor::Middle, label));
    }
    let pressure_decimals = units.decimals(Quantity::Pressure, 2);
    for (pressure, label) in chart_ticks(units, Quantity::Pressure, y_max, pressure_decimals) {
        let y = sy(pressure);
        items.push(Item::Line {
            from: (LEFT, y),
            to: (LEFT + plot_width, y),
            class: "grid",
            title: None,
        });
        items.push(text((LEFT - 6.0, y + 3.0), Anchor::End, label));
    }
    for (from, to) in [
        (
            (LEFT, TOP + plot_height),
            (LEFT + plot_width, TOP + plot_height),
        ),
        ((LEFT, TOP), (LEFT, TOP + plot_height)),
    ] {
        items.push(Item::Line {
            from,
            to,
            class: "axis",
            title: None,
        });
    }
    items.push(text(
        (LEFT + plot_width, HEIGHT - 8.0),
        Anchor::End,
        format!("Q [{}]", units.unit(Quantity::Flow)),
    ));
    items.push(text(
        (8.0, 12.0),
        Anchor::Start,
        format!("p [{}]", units.unit(Quantity::Pressure)),
    ));

    for series in &chart.series {
        if series.style == "fixed" {
            let y = sy(series.points.first().map(|point| point.1).unwrap_or(0.0));
            items.push(Item::Line {
                from: (LEFT, y),
                to: (LEFT + plot_width, y),
                class: "fixed",
                title: Some(series.name.clone()),
            });
        } else {
            items.push(Item::Polyline {
                points: series
                    .points
                    .iter()
                    .map(|&(flow, pressure)| (sx(flow), sy(pressure)))
                    .collect(),
                class: series.style,
                title: series.name.clone(),
            });
        }
    }
    // Required duty points (red circles) and operating points (blue squares).
    for point in &chart.required {
        items.push(Item::Circle {
            center: (sx(point.flow_l_min), sy(point.pressure_bar)),
            radius: 4.0,
            class: "required-point",
            title: point.tooltip.clone(),
        });
    }
    for point in &chart.operating {
        items.push(Item::Square {
            center: (sx(point.flow_l_min), sy(point.pressure_bar)),
            half: 4.5,
            class: "operating-point",
            title: point.tooltip.clone(),
        });
    }
    // Legend inside the plot.
    for (row, caption) in chart.legend.iter().enumerate() {
        items.push(Item::Text {
            at: (LEFT + 12.0, TOP + 14.0 + 15.0 * row as f64),
            anchor: Anchor::Start,
            text: caption.clone(),
            class: Some("legend"),
        });
    }
    Scene { items }
}

/// `scene` as one self-contained SVG document: presentation attributes, no
/// stylesheet, white paper, so it renders the same in the HTML report and in
/// the results window. The CSS classes stay for tests and readers.
pub(crate) fn svg(scene: &Scene) -> String {
    let mut svg = String::with_capacity(8_000);
    let _ = writeln!(
        svg,
        "<svg class=\"chart\" xmlns=\"http://www.w3.org/2000/svg\" \
         viewBox=\"0 0 {WIDTH:.0} {HEIGHT:.0}\" role=\"img\" \
         aria-label=\"Supply and system curve\" font-family=\"{SVG_FONTS}\" \
         font-size=\"{FONT_SIZE:.0}\" fill=\"{TEXT_COLOR}\"><rect width=\"{WIDTH:.0}\" \
         height=\"{HEIGHT:.0}\" fill=\"#fff\"/>"
    );
    let titled = |title: &str| format!("<title>{}</title>", html_escape(title));
    for item in &scene.items {
        let _ = match item {
            Item::Line {
                from,
                to,
                class,
                title,
            } => {
                let title = title.as_deref().map(titled).unwrap_or_default();
                let body = if title.is_empty() {
                    "/>".to_string()
                } else {
                    format!(">{title}</line>")
                };
                writeln!(
                    svg,
                    "<line class=\"{class}\" {} x1=\"{:.1}\" y1=\"{:.1}\" x2=\"{:.1}\" \
                     y2=\"{:.1}\"{body}",
                    paint_attributes(class),
                    from.0,
                    from.1,
                    to.0,
                    to.1
                )
            }
            Item::Polyline {
                points,
                class,
                title,
            } => {
                let mut list = String::new();
                for (x, y) in points {
                    let _ = write!(list, "{x:.1},{y:.1} ");
                }
                writeln!(
                    svg,
                    "<polyline class=\"{class}\" {} points=\"{}\">{}</polyline>",
                    paint_attributes(class),
                    list.trim_end(),
                    titled(title)
                )
            }
            Item::Circle {
                center,
                radius,
                class,
                title,
            } => writeln!(
                svg,
                "<circle class=\"{class}\" {} cx=\"{:.1}\" cy=\"{:.1}\" r=\"{radius}\">{}</circle>",
                paint_attributes(class),
                center.0,
                center.1,
                titled(title)
            ),
            Item::Square {
                center,
                half,
                class,
                title,
            } => writeln!(
                svg,
                "<rect class=\"{class}\" {} x=\"{:.1}\" y=\"{:.1}\" width=\"{}\" height=\"{}\">{}</rect>",
                paint_attributes(class),
                center.0 - half,
                center.1 - half,
                2.0 * half,
                2.0 * half,
                titled(title)
            ),
            Item::Text {
                at,
                anchor,
                text,
                class,
            } => {
                let anchor = match anchor {
                    Anchor::Start => String::new(),
                    Anchor::Middle => " text-anchor=\"middle\"".to_string(),
                    Anchor::End => " text-anchor=\"end\"".to_string(),
                };
                let class = class
                    .map(|class| format!(" class=\"{class}\""))
                    .unwrap_or_default();
                writeln!(
                    svg,
                    "<text x=\"{:.1}\" y=\"{:.1}\"{anchor}{class}>{}</text>",
                    at.0,
                    at.1,
                    html_escape(text)
                )
            }
        };
    }
    svg.push_str("</svg>\n");
    svg
}

/// [`paint`] as SVG presentation attributes.
fn paint_attributes(class: &str) -> String {
    let paint = paint(class);
    let mut out = Vec::new();
    match paint.fill {
        Some(fill) => out.push(format!("fill=\"{fill}\"")),
        None if paint.stroke.is_some() => out.push("fill=\"none\"".to_string()),
        None => {}
    }
    if let Some(stroke) = paint.stroke {
        out.push(format!("stroke=\"{stroke}\""));
        out.push(format!("stroke-width=\"{}\"", paint.stroke_width));
    }
    if let Some((dash, gap)) = paint.dash {
        out.push(format!("stroke-dasharray=\"{dash} {gap}\""));
    }
    out.join(" ")
}

/// The chart of `project`'s stored results as SVG.
pub(crate) fn render_curve_svg(project: &Project, meta: &ReportMeta) -> String {
    let units = crate::units::current();
    svg(&scene(&curve_chart(project, meta, units), units))
}

/// `#rrggbb` / `#rgb` as RGB in `0.0..=1.0` (the PDF colour of a paint).
pub(crate) fn rgb(hex: &str) -> (f32, f32, f32) {
    let digits = hex.trim_start_matches('#');
    let expanded: String = if digits.len() == 3 {
        digits.chars().flat_map(|c| [c, c]).collect()
    } else {
        digits.to_string()
    };
    let channel = |index: usize| {
        u8::from_str_radix(expanded.get(index..index + 2).unwrap_or("00"), 16).unwrap_or(0) as f32
            / 255.0
    };
    (channel(0), channel(2), channel(4))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paint_table_covers_every_drawn_class() {
        for class in [
            "grid",
            "axis",
            "supply",
            "demand",
            "pump",
            "fixed",
            "required-point",
            "operating-point",
        ] {
            let paint = paint(class);
            assert!(
                paint.stroke.is_some() || paint.fill.is_some(),
                "{class} has no paint"
            );
        }
        assert_eq!(rgb("#1a7f37"), (26.0 / 255.0, 127.0 / 255.0, 55.0 / 255.0));
        assert_eq!(rgb("#333"), (0.2, 0.2, 0.2));
    }
}
