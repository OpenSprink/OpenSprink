//! A small Q–H chart of a pump curve for dialogs (`DialogControl::Svg`).
//!
//! The pump catalogue, the pump add/edit dialog and the pump placement dialog show the curve
//! they are talking about instead of only a table of points. One function, [`pump_chart`],
//! draws the curve (and, when given, the nominal-speed curve, the duty point the design needs
//! and the system line) in the display units, on white paper so it reads the same in light and
//! dark themes, like the report chart (`calc::chart`).

use std::fmt::Write as _;

use crate::calc::chart::SVG_FONTS;
use crate::calc::export::html_escape;
use crate::units::{Quantity, Units};

const WIDTH: f64 = 560.0;
const HEIGHT: f64 = 260.0;
const LEFT: f64 = 52.0;
const RIGHT: f64 = 16.0;
const TOP: f64 = 14.0;
const BOTTOM: f64 = 38.0;

const CURVE: &str = "#1f5fbf";
const NOMINAL: &str = "#8aa6d6";
const DUTY: &str = "#c4372c";
const SYSTEM: &str = "#6b6b6b";
const GRID: &str = "#e2e5ea";
const AXIS: &str = "#5a5f66";
const TEXT: &str = "#333";

/// What to draw. Flows in l/min, heads in bar (SI of the plugin), converted to `units` for the
/// axes.
#[derive(Debug, Clone, Default)]
pub struct PumpChart<'a> {
    /// The curve as used (already speed-scaled), `(Q l/min, H bar)` ascending in Q.
    pub curve: &'a [(f64, f64)],
    /// The nominal-speed curve, drawn dashed when the pump runs at another speed.
    pub nominal: Option<&'a [(f64, f64)]>,
    /// The point the design needs `(Q, H)`.
    pub duty: Option<(f64, f64)>,
    /// The system line from `(0, static head)` through the duty point, `(Q, H)` points.
    pub system: Option<&'a [(f64, f64)]>,
    /// The pump's rated flow (Nennförderstrom), l/min: a red vertical line.
    pub rated: Option<f64>,
}

/// Round a positive maximum up to a "nice" axis end with about five steps.
fn nice_axis(max: f64) -> (f64, f64) {
    let max = if max.is_finite() && max > 0.0 {
        max
    } else {
        1.0
    };
    let raw = max / 5.0;
    let magnitude = 10f64.powf(raw.log10().floor());
    let step = [1.0, 2.0, 2.5, 5.0, 10.0]
        .iter()
        .map(|factor| factor * magnitude)
        .find(|candidate| *candidate >= raw * (1.0 - 1e-9))
        .unwrap_or(10.0 * magnitude);
    let end = (max / step).ceil() * step;
    (end.max(step), step)
}

fn decimals(step: f64) -> usize {
    if step >= 1.0 {
        0
    } else if step >= 0.1 {
        1
    } else {
        2
    }
}

/// The chart as one SVG document. An empty curve gives a framed "no curve" placeholder.
pub fn pump_chart(units: Units, chart: &PumpChart<'_>) -> String {
    let flow = |q: f64| units.to_display(Quantity::Flow, q);
    let head = |h: f64| units.to_display(Quantity::Pressure, h);
    let mut points: Vec<(f64, f64)> = chart.curve.to_vec();
    if let Some(nominal) = chart.nominal {
        points.extend_from_slice(nominal);
    }
    if let Some(duty) = chart.duty {
        points.push(duty);
    }
    if let Some(system) = chart.system {
        points.extend_from_slice(system);
    }
    if let Some(rated) = chart.rated.filter(|flow| *flow > 0.0) {
        points.push((rated, 0.0));
    }
    let max_q = points.iter().map(|p| flow(p.0)).fold(0.0, f64::max) * 1.05;
    let max_h = points.iter().map(|p| head(p.1)).fold(0.0, f64::max) * 1.08;
    let (q_end, q_step) = nice_axis(max_q);
    let (h_end, h_step) = nice_axis(max_h);
    let plot_w = WIDTH - LEFT - RIGHT;
    let plot_h = HEIGHT - TOP - BOTTOM;
    let x = |q: f64| LEFT + flow(q) / q_end * plot_w;
    let y = |h: f64| TOP + plot_h - head(h) / h_end * plot_h;

    let mut svg = String::with_capacity(4_000);
    let _ = write!(
        svg,
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {WIDTH:.0} {HEIGHT:.0}\" \
         font-family=\"{SVG_FONTS}\" font-size=\"10\" fill=\"{TEXT}\">\
         <rect width=\"{WIDTH:.0}\" height=\"{HEIGHT:.0}\" fill=\"#fff\"/>"
    );
    // Grid and tick labels.
    let mut q = 0.0;
    while q <= q_end * (1.0 + 1e-9) {
        let px = LEFT + q / q_end * plot_w;
        let _ = write!(
            svg,
            "<line x1=\"{px:.1}\" y1=\"{TOP:.1}\" x2=\"{px:.1}\" y2=\"{:.1}\" stroke=\"{GRID}\"/>\
             <text x=\"{px:.1}\" y=\"{:.1}\" text-anchor=\"middle\">{:.*}</text>",
            TOP + plot_h,
            TOP + plot_h + 13.0,
            decimals(q_step),
            q
        );
        q += q_step;
    }
    let mut h = 0.0;
    while h <= h_end * (1.0 + 1e-9) {
        let py = TOP + plot_h - h / h_end * plot_h;
        let _ = write!(
            svg,
            "<line x1=\"{LEFT:.1}\" y1=\"{py:.1}\" x2=\"{:.1}\" y2=\"{py:.1}\" stroke=\"{GRID}\"/>\
             <text x=\"{:.1}\" y=\"{:.1}\" text-anchor=\"end\">{:.*}</text>",
            LEFT + plot_w,
            LEFT - 5.0,
            py + 3.5,
            decimals(h_step),
            h
        );
        h += h_step;
    }
    let _ = write!(
        svg,
        "<polyline points=\"{LEFT:.1},{TOP:.1} {LEFT:.1},{:.1} {:.1},{:.1}\" fill=\"none\" \
         stroke=\"{AXIS}\"/>\
         <text x=\"{:.1}\" y=\"{:.1}\" text-anchor=\"middle\">Q ({})</text>\
         <text transform=\"translate(13 {:.1}) rotate(-90)\" text-anchor=\"middle\">H ({})</text>",
        TOP + plot_h,
        LEFT + plot_w,
        TOP + plot_h,
        LEFT + plot_w / 2.0,
        HEIGHT - 6.0,
        html_escape(units.unit(Quantity::Flow)),
        TOP + plot_h / 2.0,
        html_escape(units.unit(Quantity::Pressure)),
    );
    let polyline = |svg: &mut String, curve: &[(f64, f64)], colour: &str, extra: &str| {
        let list: Vec<String> = curve
            .iter()
            .map(|(q, h)| format!("{:.1},{:.1}", x(*q), y(*h)))
            .collect();
        let _ = write!(
            svg,
            "<polyline points=\"{}\" fill=\"none\" stroke=\"{colour}\" stroke-width=\"2\"{extra}/>",
            list.join(" ")
        );
    };
    if let Some(system) = chart.system.filter(|points| points.len() >= 2) {
        polyline(&mut svg, system, SYSTEM, " stroke-dasharray=\"2 3\"");
    }
    if let Some(nominal) = chart.nominal.filter(|points| points.len() >= 2) {
        polyline(&mut svg, nominal, NOMINAL, " stroke-dasharray=\"6 4\"");
    }
    if let Some(rated) = chart.rated.filter(|flow| *flow > 0.0) {
        let px = x(rated);
        let _ = write!(
            svg,
            "<line x1=\"{px:.1}\" y1=\"{TOP:.1}\" x2=\"{px:.1}\" y2=\"{:.1}\" stroke=\"{DUTY}\" \
             stroke-width=\"1.5\" stroke-dasharray=\"5 3\"/>\
             <text x=\"{:.1}\" y=\"{:.1}\" fill=\"{DUTY}\">{}</text>",
            TOP + plot_h,
            px + 4.0,
            TOP + 10.0,
            html_escape(crate::i18n::t("curve.rated"))
        );
    }
    if chart.curve.len() >= 2 {
        polyline(&mut svg, chart.curve, CURVE, "");
    }
    for (q, h) in chart.curve {
        let _ = write!(
            svg,
            "<circle cx=\"{:.1}\" cy=\"{:.1}\" r=\"3\" fill=\"{CURVE}\"/>",
            x(*q),
            y(*h)
        );
    }
    if let Some((q, h)) = chart.duty {
        let (px, py) = (x(q), y(h));
        let _ = write!(
            svg,
            "<path d=\"M{:.1} {py:.1}h12M{px:.1} {:.1}v12\" stroke=\"{DUTY}\" stroke-width=\"2\"/>\
             <circle cx=\"{px:.1}\" cy=\"{py:.1}\" r=\"4\" fill=\"#fff\" stroke=\"{DUTY}\" \
             stroke-width=\"2\"/>",
            px - 6.0,
            py - 6.0
        );
    }
    if chart.curve.is_empty() {
        let _ = write!(
            svg,
            "<text x=\"{:.1}\" y=\"{:.1}\" text-anchor=\"middle\" fill=\"{AXIS}\">{}</text>",
            LEFT + plot_w / 2.0,
            TOP + plot_h / 2.0,
            html_escape(crate::i18n::t("curve.no_curve"))
        );
    }
    svg.push_str("</svg>");
    svg
}

/// [`pump_chart`] as a dialog control.
pub fn pump_chart_control(
    id: &str,
    units: Units,
    chart: &PumpChart<'_>,
) -> ocs_plugin_api::dialog::DialogControl {
    ocs_plugin_api::dialog::DialogControl::Svg {
        id: id.to_string(),
        svg: pump_chart(units, chart),
        height: Some(240.0),
    }
}

/// Decades spanned by `values` (log10 floor/ceil), at least one decade.
fn decades(values: impl Iterator<Item = f64>) -> (i32, i32) {
    let (mut low, mut high) = (f64::INFINITY, f64::NEG_INFINITY);
    for value in values.filter(|value| value.is_finite() && *value > 0.0) {
        low = low.min(value.log10());
        high = high.max(value.log10());
    }
    if !low.is_finite() {
        return (0, 1);
    }
    let (low, high) = (low.floor() as i32, high.ceil() as i32);
    (low, high.max(low + 1))
}

/// A premix rheology chart: measured `(γ̇ 1/s, μ mPa·s)` points and, when given, the fitted
/// power law `μ = K·γ̇^(n−1)` (`K` in mPa·sⁿ), both on log–log axes (the premix chart).
pub fn rheology_chart(points: &[(f64, f64)], fit: Option<(f64, f64)>) -> String {
    let (x_low, x_high) = decades(points.iter().map(|p| p.0));
    let (y_low, y_high) = decades(points.iter().map(|p| p.1));
    let plot_w = WIDTH - LEFT - RIGHT;
    let plot_h = HEIGHT - TOP - BOTTOM;
    let x = |v: f64| LEFT + (v.log10() - f64::from(x_low)) / f64::from(x_high - x_low) * plot_w;
    let y =
        |v: f64| TOP + plot_h - (v.log10() - f64::from(y_low)) / f64::from(y_high - y_low) * plot_h;
    let mut svg = String::with_capacity(4_000);
    let _ = write!(
        svg,
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {WIDTH:.0} {HEIGHT:.0}\" \
         font-family=\"{SVG_FONTS}\" font-size=\"10\" fill=\"{TEXT}\">\
         <rect width=\"{WIDTH:.0}\" height=\"{HEIGHT:.0}\" fill=\"#fff\"/>"
    );
    let label = |exponent: i32| {
        let value = 10f64.powi(exponent);
        if exponent >= 0 {
            format!("{value:.0}")
        } else {
            format!("{value:.*}", (-exponent) as usize)
        }
    };
    for exponent in x_low..=x_high {
        let px = x(10f64.powi(exponent));
        let _ = write!(
            svg,
            "<line x1=\"{px:.1}\" y1=\"{TOP:.1}\" x2=\"{px:.1}\" y2=\"{:.1}\" stroke=\"{GRID}\"/>\
             <text x=\"{px:.1}\" y=\"{:.1}\" text-anchor=\"middle\">{}</text>",
            TOP + plot_h,
            TOP + plot_h + 13.0,
            label(exponent)
        );
    }
    for exponent in y_low..=y_high {
        let py = y(10f64.powi(exponent));
        let _ = write!(
            svg,
            "<line x1=\"{LEFT:.1}\" y1=\"{py:.1}\" x2=\"{:.1}\" y2=\"{py:.1}\" stroke=\"{GRID}\"/>\
             <text x=\"{:.1}\" y=\"{:.1}\" text-anchor=\"end\">{}</text>",
            LEFT + plot_w,
            LEFT - 5.0,
            py + 3.5,
            label(exponent)
        );
    }
    let _ = write!(
        svg,
        "<polyline points=\"{LEFT:.1},{TOP:.1} {LEFT:.1},{:.1} {:.1},{:.1}\" fill=\"none\" \
         stroke=\"{AXIS}\"/>\
         <text x=\"{:.1}\" y=\"{:.1}\" text-anchor=\"middle\">γ̇ (1/s)</text>\
         <text transform=\"translate(13 {:.1}) rotate(-90)\" text-anchor=\"middle\">μ (mPa·s)</text>",
        TOP + plot_h,
        LEFT + plot_w,
        TOP + plot_h,
        LEFT + plot_w / 2.0,
        HEIGHT - 6.0,
        TOP + plot_h / 2.0,
    );
    if let Some((k, n)) = fit.filter(|(k, n)| k.is_finite() && n.is_finite() && *k > 0.0) {
        let (a, b) = (10f64.powi(x_low), 10f64.powi(x_high));
        let mu = |rate: f64| k * rate.powf(n - 1.0);
        let _ = write!(
            svg,
            "<line x1=\"{:.1}\" y1=\"{:.1}\" x2=\"{:.1}\" y2=\"{:.1}\" stroke=\"{NOMINAL}\" \
             stroke-width=\"2\" stroke-dasharray=\"6 4\"/>",
            x(a),
            y(mu(a)).clamp(TOP, TOP + plot_h),
            x(b),
            y(mu(b)).clamp(TOP, TOP + plot_h)
        );
    }
    for (rate, mu) in points.iter().filter(|(r, m)| *r > 0.0 && *m > 0.0) {
        let _ = write!(
            svg,
            "<circle cx=\"{:.1}\" cy=\"{:.1}\" r=\"3\" fill=\"{CURVE}\"/>",
            x(*rate),
            y(*mu)
        );
    }
    if points.is_empty() {
        let _ = write!(
            svg,
            "<text x=\"{:.1}\" y=\"{:.1}\" text-anchor=\"middle\" fill=\"{AXIS}\">{}</text>",
            LEFT + plot_w / 2.0,
            TOP + plot_h / 2.0,
            html_escape(crate::i18n::t("curve.no_curve"))
        );
    }
    svg.push_str("</svg>");
    svg
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nice_axis_rounds_up_to_round_steps() {
        assert_eq!(nice_axis(9.3), (10.0, 2.0));
        assert_eq!(nice_axis(1430.0), (1500.0, 500.0));
        assert_eq!(nice_axis(0.0), (1.0, 0.2));
    }

    #[test]
    fn chart_draws_the_curve_points_and_the_duty_point() {
        let curve = [(0.0, 8.0), (1000.0, 7.0), (2000.0, 5.0)];
        let svg = pump_chart(
            Units::Metric,
            &PumpChart {
                curve: &curve,
                duty: Some((1500.0, 6.0)),
                ..Default::default()
            },
        );
        assert!(svg.starts_with("<svg") && svg.ends_with("</svg>"));
        assert_eq!(
            svg.matches("<circle").count(),
            4,
            "three points and the duty point"
        );
        assert!(svg.contains("Q (l/min)") && svg.contains("H (bar)"));
    }

    #[test]
    fn an_empty_curve_says_so() {
        let svg = pump_chart(Units::Metric, &PumpChart::default());
        assert!(svg.contains(crate::i18n::t("curve.no_curve")));
    }

    #[test]
    fn rheology_chart_uses_whole_decades() {
        assert_eq!(decades([3.0, 450.0].into_iter()), (0, 3));
        let svg = rheology_chart(&[(10.0, 40.0), (100.0, 20.0)], Some((80.0, 0.7)));
        assert!(svg.contains("γ̇ (1/s)") && svg.contains("stroke-dasharray"));
        assert_eq!(svg.matches("<circle").count(), 2);
    }
}
