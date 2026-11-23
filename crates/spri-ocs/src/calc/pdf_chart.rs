//! Supply/pump curve chart of the PDF report.
//!
//! The PDF draws the **same** [`Scene`] as the SVG chart (`calc::chart`):
//! [`layout`] only scales it into a millimetre box (origin bottom-left, as in
//! PDF) and maps each item onto a [`ChartShape`] with the colours of
//! [`chart::paint`]. No position, tick or colour is decided here
//! ([`chart::paint`]). No position, tick or colour is decided here, so
//! is testable without a PDF writer.

use super::chart::{self, Anchor, Item, Scene};

/// Stroke/fill colour as RGB in `0.0..=1.0`.
pub(crate) type Rgb = (f32, f32, f32);

/// Millimetres per typographic point.
const MM_PER_PT: f64 = 0.3528;
/// Helvetica advances about 0.5 em per glyph.
const GLYPH_EM: f64 = 0.5;

/// One drawing primitive of the PDF chart, in millimetres.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum ChartShape {
    /// Open polyline.
    Line {
        /// Vertices `(x, y)`.
        points: Vec<(f64, f64)>,
        /// Stroke colour.
        color: Rgb,
        /// Stroke width in points.
        width_pt: f32,
        /// Dashed stroke.
        dashed: bool,
    },
    /// Filled closed polygon (point markers).
    Fill {
        /// Vertices `(x, y)`.
        points: Vec<(f64, f64)>,
        /// Fill colour.
        color: Rgb,
    },
    /// Text with its baseline starting at `(x, y)`.
    Text {
        /// Left end of the baseline.
        x: f64,
        /// Baseline height.
        y: f64,
        /// The text.
        text: String,
        /// Font size in points.
        size_pt: f32,
        /// Text colour.
        color: Rgb,
    },
}

/// Lay `scene` out in a box whose lower-left corner is `(x_mm, y_mm)`,
/// keeping the scene's aspect ratio (centred horizontally).
pub(crate) fn layout(
    scene: &Scene,
    x_mm: f64,
    y_mm: f64,
    width_mm: f64,
    height_mm: f64,
) -> Vec<ChartShape> {
    let scale = (width_mm / chart::WIDTH).min(height_mm / chart::HEIGHT);
    let left = x_mm + (width_mm - chart::WIDTH * scale) / 2.0;
    let map = |(x, y): (f64, f64)| (left + x * scale, y_mm + (chart::HEIGHT - y) * scale);
    let pt = |units: f64| (units * scale / MM_PER_PT) as f32;
    let size_pt = pt(chart::FONT_SIZE);
    let text_color = chart::rgb(chart::TEXT_COLOR);
    let stroke = |class: &str, points: Vec<(f64, f64)>| {
        let paint = chart::paint(class);
        paint.stroke.map(|color| ChartShape::Line {
            points,
            color: chart::rgb(color),
            width_pt: pt(paint.stroke_width),
            dashed: paint.dash.is_some(),
        })
    };
    let fill = |class: &str, points: Vec<(f64, f64)>| {
        chart::paint(class).fill.map(|color| ChartShape::Fill {
            points,
            color: chart::rgb(color),
        })
    };
    let mut shapes = Vec::new();
    for item in &scene.items {
        match item {
            Item::Line {
                from, to, class, ..
            } => shapes.extend(stroke(class, vec![map(*from), map(*to)])),
            Item::Polyline { points, class, .. } => {
                shapes.extend(stroke(class, points.iter().copied().map(map).collect()))
            }
            Item::Circle {
                center,
                radius,
                class,
                ..
            } => {
                let (x, y) = map(*center);
                shapes.extend(fill(class, circle(x, y, radius * scale)));
            }
            Item::Square {
                center,
                half,
                class,
                ..
            } => {
                let (x, y) = map(*center);
                let h = half * scale;
                shapes.extend(fill(
                    class,
                    vec![
                        (x - h, y - h),
                        (x + h, y - h),
                        (x + h, y + h),
                        (x - h, y + h),
                    ],
                ));
            }
            Item::Text {
                at, anchor, text, ..
            } => {
                let (x, y) = map(*at);
                let width = text.chars().count() as f64 * f64::from(size_pt) * GLYPH_EM * MM_PER_PT;
                let x = match anchor {
                    Anchor::Start => x,
                    Anchor::Middle => x - width / 2.0,
                    Anchor::End => x - width,
                };
                shapes.push(ChartShape::Text {
                    x,
                    y,
                    text: text.clone(),
                    size_pt,
                    color: text_color,
                });
            }
        }
    }
    shapes
}

/// Regular 16-gon approximating a circle of `radius_mm`.
fn circle(x: f64, y: f64, radius_mm: f64) -> Vec<(f64, f64)> {
    (0..16)
        .map(|step| {
            let angle = f64::from(step) * std::f64::consts::TAU / 16.0;
            (x + radius_mm * angle.cos(), y + radius_mm * angle.sin())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calc::export::{ChartPoint, CurveChart, CurveSeries};
    use crate::units::Units;

    fn chart() -> CurveChart {
        CurveChart {
            series: vec![CurveSeries {
                name: "Pump".to_string(),
                points: vec![(0.0, 8.0), (500.0, 7.0), (1000.0, 5.0)],
                style: "pump",
            }],
            x_max_l_min: 1200.0,
            y_max_bar: 10.0,
            demand_exponent: 1.85,
            required: vec![ChartPoint {
                flow_l_min: 600.0,
                pressure_bar: 4.0,
                tooltip: String::new(),
            }],
            operating: vec![ChartPoint {
                flow_l_min: 600.0,
                pressure_bar: 6.5,
                tooltip: String::new(),
            }],
            legend: vec!["Pump curve".to_string(), "Duty point".to_string()],
        }
    }

    fn texts(shapes: &[ChartShape]) -> Vec<&str> {
        shapes
            .iter()
            .filter_map(|shape| match shape {
                ChartShape::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn metric_chart_has_axes_ticks_curve_and_markers() {
        let shapes = layout(
            &chart::scene(&chart(), Units::Metric),
            15.0,
            100.0,
            180.0,
            85.0,
        );
        let texts = texts(&shapes);
        assert!(texts.contains(&"Q [l/min]") && texts.contains(&"p [bar]"));
        for tick in ["0", "400", "600", "800", "1000", "1200", "2.00", "10.00"] {
            assert!(texts.contains(&tick), "missing tick {tick}: {texts:?}");
        }
        assert!(texts.contains(&"Pump curve"));
        let curve = shapes.iter().find_map(|shape| match shape {
            ChartShape::Line {
                points, width_pt, ..
            } if points.len() == 3 && *width_pt > 1.0 => Some(points.clone()),
            _ => None,
        });
        let curve = curve.expect("pump curve polyline");
        // x grows with flow, y falls with the head; everything inside the box.
        assert!(curve[0].0 < curve[2].0 && curve[0].1 > curve[2].1);
        assert!(curve
            .iter()
            .all(|&(x, y)| (15.0..=195.0).contains(&x) && (100.0..=185.0).contains(&y)));
        let fills = shapes
            .iter()
            .filter(|shape| matches!(shape, ChartShape::Fill { .. }))
            .count();
        assert_eq!(fills, 2, "one required and one operating marker");
    }

    #[test]
    fn us_chart_axes_are_in_gpm_and_psi() {
        // 1200 l/min = 317.0 gpm; 10 bar = 145.04 psi.
        let shapes = layout(&chart::scene(&chart(), Units::Us), 15.0, 100.0, 180.0, 85.0);
        let texts = texts(&shapes);
        assert!(texts.contains(&"Q [gpm]") && texts.contains(&"p [psi]"));
        // Round gpm labels up to the axis end (317 gpm).
        assert!(texts.contains(&"300"), "{texts:?}");
        assert!(texts.contains(&"145.0"), "{texts:?}");
        assert!(!texts.iter().any(|text| text.contains("bar")));
    }
}
