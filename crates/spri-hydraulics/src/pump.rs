//! Pump-curve model and interpolation (Pumpenkennlinie).
//!
//! A pump is stored as `W`/`D` point pairs (flow l/min, pressure bar); a
//! Reinsch-style cubic smoothing spline is used for drawing and duty-point
//! intersection (`p(Q) = y_i + C·t + B·t² + A·t³`, T = 100, Moré update).
//! That fit is a display/duty-check artefact: for **solving** the network we need a
//! monotone, invertible, differentiable model of the same point data ("pumps use the
//! curve derivative"). We therefore interpolate the points with a **monotone
//! cubic Hermite** (Fritsch–Carlson) spline, which:
//!
//! * reproduces every catalog point exactly (as the fitted spline's nodes do),
//! * never overshoots between points (monotone data → monotone curve),
//! * has a closed-form derivative for the Newton solver,
//! * can be inverted segment-wise for `q(p)`.
//!
//! Published fire-pump curves may **rise** from shut-off to a peak before they fall
//! (e.g. the Grundfos Fire NKF data in `spri-catalog/data/pumps/grundfos.json`). Such a
//! curve is accepted: the Hermite fit and its derivative reproduce the printed points on
//! both sides of the peak, and [`PumpCurve::peak`] exposes the pre-peak maximum so the
//! calculation can warn when the solved duty point lies on the unstable left branch.
//!
//! All quantities are native: flow in l/min, head (pressure rise) in bar — the units of
//! `PUMPKENN.dat` / the XML `<Pump>` elements (`Pressure` in bar, `Flow` in l/min).

use crate::error::HydError;

/// Rise above shut-off head (bar) below which a pump curve counts as flat.
///
/// The catalog stores published points rounded to 0.01 bar; this tolerance
/// ignores that rounding and never hides a real pre-peak rise (the smallest
/// published hump is ~0.05 bar).
pub const PEAK_RISE_TOLERANCE_BAR: f64 = 1.0e-3;

/// A pump (or supply) characteristic curve: head `H(q)` in bar for flow `q` in l/min.
///
/// Modelled as a monotone cubic Hermite through the input points (see module docs). Points are
/// stored sorted by ascending flow.
#[derive(Debug, Clone, PartialEq)]
pub struct PumpCurve {
    /// Sorted input points `(q [l/min], H [bar])`.
    points: Vec<(f64, f64)>,
    /// Hermite slopes `dH/dq` per point, same length as `points`.
    slopes: Vec<f64>,
}

impl PumpCurve {
    /// Build a curve from `(flow l/min, head bar)` points. They are sorted by flow; flows must
    /// be finite, non-negative and strictly increasing after sorting, heads finite.
    pub fn new(points: Vec<(f64, f64)>) -> Result<Self, HydError> {
        let mut points = points;
        points.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
        if points.len() < 2 {
            return Err(HydError::InvalidInput(
                "pump curve needs at least 2 (flow, head) points".into(),
            ));
        }
        for w in points.windows(2) {
            if !w[0].0.is_finite()
                || !w[1].0.is_finite()
                || !w[0].1.is_finite()
                || !w[1].1.is_finite()
            {
                return Err(HydError::InvalidInput(
                    "pump curve point is not finite".into(),
                ));
            }
            if w[1].0 <= w[0].0 {
                return Err(HydError::InvalidInput(
                    "pump curve flows must be strictly increasing".into(),
                ));
            }
        }
        let slopes = fritsch_carlson_slopes(&points);
        Ok(PumpCurve { points, slopes })
    }

    /// The catalog points `(q [l/min], H [bar])`, ascending by flow.
    pub fn points(&self) -> &[(f64, f64)] {
        &self.points
    }

    /// The pre-peak maximum `(q [l/min], H [bar])` of a curve that **rises**
    /// from shut-off, or `None` for a monotonically non-increasing curve.
    ///
    /// Published fire-pump curves can rise by a few percent before their peak
    /// (Grundfos Fire NKF records 101/105–112). The peak is the
    /// highest catalog point; a rise below [`PEAK_RISE_TOLERANCE_BAR`] is
    /// treated as numerical noise so flat selection-table curves never report
    /// an unstable branch.
    pub fn peak(&self) -> Option<(f64, f64)> {
        let first_h = self.points[0].1;
        let mut peak = self.points[0];
        for &point in &self.points[1..] {
            if point.1 > peak.1 {
                peak = point;
            }
        }
        (peak.1 > first_h + PEAK_RISE_TOLERANCE_BAR).then_some(peak)
    }

    /// The largest rise of head **after** the curve has already fallen — a
    /// kink that a measured pump curve does not have (typically a digitising
    /// or transcription error). `(flow at the rise in l/min, rise in % of the
    /// head before it)`; `None` when the curve never rises again after a fall
    /// (a genuine pre-peak hump at the start is not a kink).
    pub fn valley_rise(&self) -> Option<(f64, f64)> {
        let mut fallen = false;
        let mut worst: Option<(f64, f64)> = None;
        for w in self.points.windows(2) {
            let (_, h0) = w[0];
            let (q1, h1) = w[1];
            if h1 < h0 {
                fallen = true;
            } else if fallen && h1 > h0 && h0 > 0.0 {
                let rise = (h1 - h0) / h0 * 100.0;
                if !worst.is_some_and(|(_, best)| rise <= best) {
                    worst = Some((q1, rise));
                }
            }
        }
        worst
    }

    /// Highest head `H` in bar over the catalog points (the shut-off head of a
    /// falling curve, the peak head of a curve with a pre-peak rise).
    pub fn max_head_bar(&self) -> f64 {
        self.points
            .iter()
            .map(|(_, head)| *head)
            .fold(f64::NEG_INFINITY, f64::max)
    }

    /// Head `H(q)` in bar. Outside the point range the curve is extended linearly along the
    /// end slopes (documented extrapolation; the solver clamps the resulting flow to ≥ 0).
    pub fn head_bar(&self, q_lpm: f64) -> f64 {
        let n = self.points.len();
        if q_lpm <= self.points[0].0 {
            return self.points[0].1 + self.slopes[0] * (q_lpm - self.points[0].0);
        }
        if q_lpm >= self.points[n - 1].0 {
            return self.points[n - 1].1 + self.slopes[n - 1] * (q_lpm - self.points[n - 1].0);
        }
        let i = self.segment_index(q_lpm);
        let (x0, y0) = self.points[i];
        let (x1, y1) = self.points[i + 1];
        let h = x1 - x0;
        let t = q_lpm - x0;
        // Hermite basis (the cubic form evaluates `y_i + C·t + B·t² + A·t³` on its segment).
        let h00 = 2.0 * (t / h).powi(3) - 3.0 * (t / h).powi(2) + 1.0;
        let h10 = (t / h).powi(3) - 2.0 * (t / h).powi(2) + t / h;
        let h01 = -2.0 * (t / h).powi(3) + 3.0 * (t / h).powi(2);
        let h11 = (t / h).powi(3) - (t / h).powi(2);
        h00 * y0 + h10 * h * self.slopes[i] + h01 * y1 + h11 * h * self.slopes[i + 1]
    }

    /// Derivative `dH/dq` in bar per (l/min) — the curve derivative the Newton solver needs.
    pub fn dhead_dq(&self, q_lpm: f64) -> f64 {
        let n = self.points.len();
        if q_lpm <= self.points[0].0 {
            return self.slopes[0];
        }
        if q_lpm >= self.points[n - 1].0 {
            return self.slopes[n - 1];
        }
        let i = self.segment_index(q_lpm);
        let (x0, _) = self.points[i];
        let (x1, _) = self.points[i + 1];
        let h = x1 - x0;
        let t = q_lpm - x0;
        let m0 = self.slopes[i];
        let m1 = self.slopes[i + 1];
        // d/dt of the Hermite basis.
        let dh00 = (6.0 * (t / h).powi(2) - 6.0 * (t / h)) / h;
        let dh10 = 3.0 * (t / h).powi(2) - 4.0 * (t / h) + 1.0;
        let dh01 = (-6.0 * (t / h).powi(2) + 6.0 * (t / h)) / h;
        let dh11 = 3.0 * (t / h).powi(2) - 2.0 * (t / h);
        dh00 * self.points[i].1 + dh10 * m0 + dh01 * self.points[i + 1].1 + dh11 * m1
    }

    /// Invert the curve: flow `q` in l/min at which the curve delivers `head_bar`.
    ///
    /// Scans the segments for a bracketing pair and solves the cubic with a safeguarded
    /// Newton iteration (bisection fallback). Outside the point range the end slopes are used
    /// for linear extrapolation and the result is clamped to ≥ 0 (a pump cannot deliver
    /// negative flow; a required head above the curve's start head → `q = 0` on a descending
    /// curve).
    pub fn flow_at_head_bar(&self, head_bar: f64) -> f64 {
        let n = self.points.len();
        let h_first = self.points[0].1;
        let h_last = self.points[n - 1].1;
        // Above the curve's start head / below its end head: linear extrapolation + clamp.
        // NaN-aware clamps: `f64::max` would mask a NaN extrapolation into 0.0
        let clamp0 = |x: f64| if x.is_nan() { f64::NAN } else { x.max(0.0) };
        if head_bar >= h_first && h_first >= h_last && self.peak().is_none() {
            // descending curve without a pre-peak rise: extrapolate leftwards
            // from the first point. A hump curve must fall through to the
            // segment scan, where the rising branch has a real solution.
            let m = self.slopes[0];
            if m < 0.0 {
                return clamp0(self.points[0].0 + (head_bar - h_first) / m);
            }
            return self.points[0].0;
        }
        if head_bar <= h_last && h_last <= h_first {
            let m = self.slopes[n - 1];
            if m < 0.0 {
                return clamp0(self.points[n - 1].0 + (head_bar - h_last) / m);
            }
            return self.points[n - 1].0;
        }
        // Bracket a segment whose end heads straddle the target.
        for i in 0..n - 1 {
            let ya = self.points[i].1;
            let yb = self.points[i + 1].1;
            let lo = ya.min(yb);
            let hi = ya.max(yb);
            if head_bar >= lo && head_bar <= hi {
                return self.invert_segment(i, head_bar);
            }
        }
        // No bracket (non-monotone curve outside sampled range): nearest endpoint.
        let d_first = (head_bar - h_first).abs();
        let d_last = (head_bar - h_last).abs();
        if d_first <= d_last {
            self.points[0].0
        } else {
            self.points[n - 1].0
        }
    }

    /// Bisection inversion on segment `i` (head target already known to lie between the
    /// segment end heads). Robust for monotone segments and immune to derivative trouble;
    /// 60 halvings are below double precision on any realistic segment width.
    fn invert_segment(&self, i: usize, head_bar: f64) -> f64 {
        let (x0, _) = self.points[i];
        let (x1, _) = self.points[i + 1];
        let f0 = self.head_bar(x0) - head_bar;
        let mut lo = x0;
        let mut hi = x1;
        for _ in 0..60 {
            let mid = 0.5 * (lo + hi);
            let fm = self.head_bar(mid) - head_bar;
            if fm == 0.0 || hi - lo <= 1e-12 {
                return mid;
            }
            if (fm > 0.0) == (f0 > 0.0) {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        0.5 * (lo + hi)
    }

    /// Index `i` of the segment `[i, i+1]` containing `q_lpm` (caller guarantees interior).
    fn segment_index(&self, q_lpm: f64) -> usize {
        // Linear scan is fine for typical catalog curves (≤ a dozen points).
        let n = self.points.len();
        for i in 0..n - 1 {
            if q_lpm >= self.points[i].0 && q_lpm <= self.points[i + 1].0 {
                return i;
            }
        }
        n - 2
    }
}

/// Fritsch–Carlson monotone slopes for the Hermite interpolant
/// (monotone data → no overshoot; a well-behaved pump model).
fn fritsch_carlson_slopes(points: &[(f64, f64)]) -> Vec<f64> {
    let n = points.len();
    let mut h = vec![0.0; n - 1];
    let mut delta = vec![0.0; n - 1];
    for i in 0..n - 1 {
        h[i] = points[i + 1].0 - points[i].0;
        delta[i] = (points[i + 1].1 - points[i].1) / h[i];
    }
    let mut m = vec![0.0; n];
    m[0] = delta[0];
    m[n - 1] = delta[n - 2];
    for i in 1..n - 1 {
        // At a local extremum (the peak of a curve with a pre-peak rise) the
        // slope is 0, or the cubic overshoots the points next to it.
        m[i] = if delta[i - 1] * delta[i] <= 0.0 {
            0.0
        } else {
            (delta[i - 1] + delta[i]) / 2.0
        };
    }
    for i in 0..n - 1 {
        if delta[i] == 0.0 {
            m[i] = 0.0;
            m[i + 1] = 0.0;
            continue;
        }
        // A slope pointing against its segment (only possible at the ends)
        // is flattened: Fritsch–Carlson's α, β ≥ 0 condition.
        if m[i] / delta[i] < 0.0 {
            m[i] = 0.0;
        }
        if m[i + 1] / delta[i] < 0.0 {
            m[i + 1] = 0.0;
        }
        let alpha = m[i] / delta[i];
        let beta = m[i + 1] / delta[i];
        let s = alpha * alpha + beta * beta;
        if s > 9.0 {
            let tau = 3.0 / s.sqrt();
            m[i] = tau * alpha * delta[i];
            m[i + 1] = tau * beta * delta[i];
        }
    }
    m
}

/// Whether `curve` brackets the power-law system line through `(q_ref, p_ref)`
/// (gate B): the line lies at or below the curve's **first** point and the
/// curve's **last** point lies at or below the line,
/// `p_ref·(q_0/q_ref)^exp ≤ p_0` and `p_n ≤ p_ref·(q_n/q_ref)^exp`, each within
/// `tol_bar`. The gate has no tolerance of its own (callers pass `0.0` for it);
/// it does not test the curve at `q_ref` (that is the separate reach/margin
/// gate).
///
/// The one predicate for the catalog eligibility list and the report's
/// `n.OK` bracketing gate. `false` for a non-positive or
/// non-finite reference point or a non-finite exponent/tolerance.
pub fn curve_crosses_system_line(
    curve: &PumpCurve,
    q_ref_l_min: f64,
    p_ref_bar: f64,
    exponent: f64,
    tol_bar: f64,
) -> bool {
    if !q_ref_l_min.is_finite()
        || q_ref_l_min <= 0.0
        || !p_ref_bar.is_finite()
        || p_ref_bar < 0.0
        || !exponent.is_finite()
        || !tol_bar.is_finite()
    {
        return false;
    }
    let (Some(&(q_first, p_first)), Some(&(q_last, p_last))) =
        (curve.points().first(), curve.points().last())
    else {
        return false;
    };
    let line = |q: f64| p_ref_bar * (q.max(0.0) / q_ref_l_min).powf(exponent);
    line(q_first) <= p_first + tol_bar && p_last <= line(q_last) + tol_bar
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_rise_after_a_fall_is_a_valley_kink_but_a_pre_peak_hump_is_not() {
        let hump = PumpCurve::new(vec![(0.0, 5.0), (500.0, 5.2), (1000.0, 4.0)]).expect("curve");
        assert_eq!(hump.valley_rise(), None);
        let kink = PumpCurve::new(vec![(0.0, 9.1), (383.0, 8.17), (571.0, 8.87), (900.0, 6.0)])
            .expect("curve");
        let (flow, rise) = kink.valley_rise().expect("kink");
        assert_eq!(flow, 571.0);
        assert!((rise - 8.568).abs() < 0.01, "{rise}");
    }

    #[test]
    fn a_humped_curve_does_not_overshoot_its_points() {
        // Pre-peak rise: 5.0 → 5.2 (peak) → 4.0 bar. Between two points the
        // interpolated head stays within their range (monotone segments).
        let curve = PumpCurve::new(vec![(0.0, 5.0), (500.0, 5.2), (1000.0, 4.0), (1500.0, 2.0)])
            .expect("curve");
        for step in 0..=300 {
            let q = 5.0 * f64::from(step);
            let head = curve.head_bar(q);
            assert!(head <= 5.2 + 1e-12, "overshoot {head} at {q}");
        }
        assert_eq!(curve.dhead_dq(500.0), 0.0, "flat at the peak");
    }

    use super::*;
    use approx::assert_relative_eq;

    /// A simple decreasing curve: H = 6 bar at 0 l/min down to 1 bar at 3000 l/min (3 points).
    fn curve() -> PumpCurve {
        PumpCurve::new(vec![(0.0, 6.0), (1500.0, 4.0), (3000.0, 1.0)]).expect("valid curve")
    }

    #[test]
    fn points_are_reproduced_exactly() {
        let c = curve();
        for &(q, h) in c.points() {
            assert_relative_eq!(c.head_bar(q), h, max_relative = 1e-12);
        }
    }

    #[test]
    fn interior_is_monotone_no_overshoot() {
        let c = curve();
        let mut prev = c.head_bar(0.0);
        for i in 1..=300 {
            let h = c.head_bar(i as f64 * 10.0);
            assert!(h <= prev + 1e-12, "overshoot at q = {}", i * 10);
            prev = h;
        }
    }

    #[test]
    fn inversion_roundtrip() {
        let c = curve();
        for q in [0.0, 250.0, 1500.0, 2200.0, 3000.0] {
            let h = c.head_bar(q);
            let q2 = c.flow_at_head_bar(h);
            assert_relative_eq!(q2, q, max_relative = 1e-6);
        }
    }

    #[test]
    fn out_of_range_extrapolation_is_clamped() {
        let c = curve();
        // Required head above the curve start → 0 flow (pump cannot deliver).
        assert_eq!(c.flow_at_head_bar(9.0), 0.0);
        // Below the end head → linear extension along the end slope.
        let q = c.flow_at_head_bar(0.0);
        assert!(q > 3000.0, "q = {q}");
        // Negative flow never.
        assert!(c.flow_at_head_bar(100.0) >= 0.0);
    }

    #[test]
    fn derivative_matches_finite_difference() {
        let c = curve();
        for q in [100.0, 750.0, 1500.0, 2500.0] {
            let d = c.dhead_dq(q);
            let eps = 1e-3;
            let fd = (c.head_bar(q + eps) - c.head_bar(q - eps)) / (2.0 * eps);
            assert_relative_eq!(d, fd, max_relative = 1e-6);
        }
    }

    #[test]
    fn hump_curve_inverts_on_the_rising_branch() {
        // A target between shut-off and the peak used to hit
        // the "head at or above shut-off" short-cut and return 0 l/min.
        let hump = PumpCurve::new(vec![
            (0.0, 6.0),
            (150.0, 6.15),
            (300.0, 6.2),
            (600.0, 5.9),
            (3000.0, 2.0),
        ])
        .expect("valid curve");
        assert!(hump.peak().is_some(), "the fixture must have a hump");
        let q = hump.flow_at_head_bar(6.1);
        assert!(q > 0.0 && q < 300.0, "rising-branch flow, got {q} l/min");
        assert_relative_eq!(hump.head_bar(q), 6.1, max_relative = 1e-6);
    }

    #[test]
    fn pre_peak_rise_is_reported_and_monotone_curves_are_not() {
        // Published hump: shut-off 6.0 → peak 6.2 at 300 l/min → falling.
        let hump = PumpCurve::new(vec![
            (0.0, 6.0),
            (150.0, 6.15),
            (300.0, 6.2),
            (600.0, 5.9),
            (3000.0, 2.0),
        ])
        .expect("valid curve");
        assert_eq!(hump.peak(), Some((300.0, 6.2)));
        assert_relative_eq!(hump.max_head_bar(), 6.2, epsilon = 1e-12);
        // The Hermite fit follows the rise on both sides of the peak.
        assert!(hump.head_bar(150.0) > hump.head_bar(0.0));
        assert!(hump.head_bar(600.0) < hump.head_bar(300.0));

        // A falling curve has no pre-peak maximum.
        assert_eq!(curve().peak(), None);
        assert_relative_eq!(curve().max_head_bar(), 6.0, epsilon = 1e-12);

        // Selection-table rounding (flat at the top) is not a rise.
        let flat =
            PumpCurve::new(vec![(0.0, 72.98), (5.0, 72.98), (20.0, 72.9)]).expect("valid curve");
        assert_eq!(flat.peak(), None);
    }

    #[test]
    fn system_line_crossing_uses_the_given_exponent() {
        // End at 1500 l/min, 9 bar; line through (1000 l/min, 4 bar):
        // 1.5^1.85 · 4 ≈ 8.47 bar (end is above the line → no bracket),
        // 1.5^2.0 · 4 = 9.00 bar (end lies on the line → bracket).
        let c =
            PumpCurve::new(vec![(0.0, 10.0), (1000.0, 9.0), (1500.0, 9.0)]).expect("valid curve");
        assert!(!curve_crosses_system_line(&c, 1000.0, 4.0, 1.85, 0.0));
        assert!(curve_crosses_system_line(&c, 1000.0, 4.0, 2.0, 0.0));
        // The tolerance is the caller's: 0.6 bar admits the Hazen case too.
        assert!(curve_crosses_system_line(&c, 1000.0, 4.0, 1.85, 0.6));
    }

    #[test]
    fn bracketing_tests_the_curve_endpoints_not_the_reference_flow() {
        // Gate B: line at the first point ≤ curve start,
        // curve end ≤ line at the last point. A curve ending before q_ref can
        // still bracket (the reach check is the caller's, gate A / list).
        let c = PumpCurve::new(vec![(0.0, 6.0), (1500.0, 1.0)]).expect("valid curve");
        assert!(curve_crosses_system_line(&c, 1600.0, 4.0, 2.0, 0.0));
        // A curve starting below the line (line at q_0 = 500 is 1 bar, start
        // 0.5 bar) does not bracket.
        let low = PumpCurve::new(vec![(500.0, 0.5), (1500.0, 0.2)]).expect("valid curve");
        assert!(!curve_crosses_system_line(&low, 1000.0, 4.0, 2.0, 0.0));
    }

    #[test]
    fn rejects_bad_input() {
        assert!(PumpCurve::new(vec![(0.0, 5.0)]).is_err());
        assert!(PumpCurve::new(vec![(0.0, 5.0), (0.0, 3.0)]).is_err());
        assert!(PumpCurve::new(vec![(100.0, 5.0), (0.0, 3.0)]).is_ok()); // sorted internally
    }
}
