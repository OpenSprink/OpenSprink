//! Dry pipe valve and accelerator data for the water-delivery-time
//! calculation: differential trip ratio and minimum supervisory air pressure
//! per manufacturer datasheet, and the accelerator trip models.
//!
//! Sources (summarised in `docs/DELIVERY_TIME.md`):
//! Tyco TFP1020 Table B (DPV-1), Viking F_022111 Table 2 (G-6000/G-4000),
//! Reliable Bulletin 338 (March 2024) Table F and trip-ratio equation
//! (DDX-LP), Reliable Bulletin 323 Table B (Model B1 accelerator). The generic
//! valve uses the 5.5 : 1 ratio and NFPA 13's rule "20 psi above the trip
//! pressure" for the air pressure when no valve instructions apply.

use crate::i18n::t;

/// psi → bar.
const BAR_PER_PSI: f64 = 0.068_947_57;

/// Dry pipe valve model (sets the trip ratio and the minimum air pressure).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DryValve {
    /// Differential valve 5.5 : 1, air = trip pressure + 20 psi (1.38 bar).
    #[default]
    Generic,
    /// Tyco DPV-1 (5.5 : 1, TFP1020 Table B).
    TycoDpv1,
    /// Viking G-6000 / G-4000 (5.75 : 1, F_022111 Table 2).
    VikingG,
    /// Reliable DDX-LP low-pressure system (variable ratio, Bulletin 338).
    ReliableDdxLp,
}

/// `(maximum water supply pressure, minimum air pressure)` in psi.
type AirTable = &'static [(f64, f64)];

/// Tyco TFP1020 Table B, lower end of each air pressure range.
const TYCO_DPV1: AirTable = &[
    (20.0, 10.0),
    (60.0, 15.0),
    (80.0, 20.0),
    (100.0, 25.0),
    (120.0, 30.0),
    (145.0, 35.0),
    (165.0, 40.0),
    (185.0, 45.0),
    (205.0, 50.0),
    (225.0, 55.0),
    (250.0, 60.0),
];
/// Viking F_022111 Table 2, "Air Pressure Setting Minimum".
const VIKING_G: AirTable = &[
    (50.0, 22.0),
    (75.0, 26.0),
    (100.0, 30.0),
    (125.0, 34.0),
    (150.0, 38.0),
    (175.0, 42.0),
    (200.0, 45.0),
    (225.0, 49.0),
    (250.0, 53.0),
];
/// Reliable Bulletin 338 (March 2024) Table F, "Not Less Than".
const RELIABLE_DDX_LP: AirTable = &[
    (20.0, 8.0),
    (30.0, 10.0),
    (50.0, 12.0),
    (75.0, 13.0),
    (100.0, 15.0),
    (125.0, 16.0),
    (150.0, 17.0),
    (175.0, 18.0),
    (200.0, 19.0),
    (225.0, 21.0),
    (250.0, 22.0),
    (275.0, 23.0),
    (300.0, 24.0),
];

/// Minimum air pressure from a valve's own data.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MinimumAir {
    /// Minimum supervisory air pressure, bar gauge.
    pub gauge_bar: f64,
    /// The static pressure lies above the table's last row (its value is used).
    pub beyond_table: bool,
}

impl DryValve {
    /// All models in dialog order.
    pub const ALL: [DryValve; 4] = [
        DryValve::Generic,
        DryValve::TycoDpv1,
        DryValve::VikingG,
        DryValve::ReliableDdxLp,
    ];

    /// Dialog index.
    pub fn index(self) -> usize {
        Self::ALL
            .iter()
            .position(|valve| *valve == self)
            .unwrap_or_default()
    }

    /// Model from a dialog index; unknown indices fall back to generic.
    pub fn from_index(index: usize) -> Self {
        Self::ALL.get(index).copied().unwrap_or_default()
    }

    /// Display label.
    pub fn label(self) -> &'static str {
        match self {
            DryValve::Generic => t("dry_valve.generic"),
            DryValve::TycoDpv1 => t("dry_valve.tyco_dpv1"),
            DryValve::VikingG => t("dry_valve.viking_g"),
            DryValve::ReliableDdxLp => t("dry_valve.reliable_ddx_lp"),
        }
    }

    /// Datasheet the values come from.
    pub fn source(self) -> &'static str {
        match self {
            DryValve::Generic => t("dry_valve.source_generic"),
            DryValve::TycoDpv1 => "Tyco TFP1020 Table B",
            DryValve::VikingG => "Viking F_022111 Table 2",
            DryValve::ReliableDdxLp => "Reliable Bulletin 338 (03/2024) Table F",
        }
    }

    /// Differential trip ratio (water : air) at a static water pressure at
    /// the valve (bar gauge).
    pub fn trip_ratio(self, static_bar: f64) -> f64 {
        match self {
            DryValve::Generic | DryValve::TycoDpv1 => 5.5,
            DryValve::VikingG => 5.75,
            // Bulletin 338: ratio = 0.811 × static (bar) + 4.
            DryValve::ReliableDdxLp => 0.811 * static_bar.max(0.0) + 4.0,
        }
    }

    /// Minimum supervisory air pressure for a static water pressure at the
    /// valve (bar gauge): the row whose maximum supply pressure is not below
    /// the static pressure (the datasheets give no interpolation).
    pub fn minimum_air(self, static_bar: f64) -> MinimumAir {
        let table = match self {
            DryValve::Generic => {
                let trip = static_bar.max(0.0) / self.trip_ratio(static_bar);
                return MinimumAir {
                    gauge_bar: trip + 20.0 * BAR_PER_PSI,
                    beyond_table: false,
                };
            }
            DryValve::TycoDpv1 => TYCO_DPV1,
            DryValve::VikingG => VIKING_G,
            DryValve::ReliableDdxLp => RELIABLE_DDX_LP,
        };
        let static_psi = static_bar / BAR_PER_PSI;
        // Rounding of the bar conversions: a static pressure within 0.5 psi
        // of a row belongs to that row.
        let row = table.iter().find(|(supply, _)| static_psi <= supply + 0.5);
        let (beyond_table, air_psi) = match row {
            Some(&(_, air)) => (false, air),
            None => (true, table.last().map_or(0.0, |&(_, air)| air)),
        };
        MinimumAir {
            gauge_bar: air_psi * BAR_PER_PSI,
            beyond_table,
        }
    }
}

/// How the accelerator (quick-opening device) trips the valve.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AcceleratorMethod {
    /// After the air pressure has fallen by a set amount, plus a mechanical
    /// delay (Reliable Model B1, Bulletin 323: 3.5 psi + 1 s).
    #[default]
    PressureDrop,
    /// At a fixed time after the heads open (manufacturer value or test,
    /// e.g. Reliable Bulletin 338: B1 10 s, Model C 3 s).
    FixedTime,
}

impl AcceleratorMethod {
    /// All methods in dialog order.
    pub const ALL: [AcceleratorMethod; 2] = [
        AcceleratorMethod::PressureDrop,
        AcceleratorMethod::FixedTime,
    ];

    /// Dialog index.
    pub fn index(self) -> usize {
        Self::ALL
            .iter()
            .position(|method| *method == self)
            .unwrap_or_default()
    }

    /// Method from a dialog index.
    pub fn from_index(index: usize) -> Self {
        Self::ALL.get(index).copied().unwrap_or_default()
    }

    /// Display label.
    pub fn label(self) -> &'static str {
        match self {
            AcceleratorMethod::PressureDrop => t("dry_valve.accelerator_pressure_drop"),
            AcceleratorMethod::FixedTime => t("dry_valve.accelerator_fixed_time"),
        }
    }
}

/// Reliable Model B1 (Bulletin 323): trip after a 3.5 psi drop.
pub const DEFAULT_ACCELERATOR_DROP_BAR: f64 = 3.5 * BAR_PER_PSI;
/// Reliable Model B1 (Bulletin 323): 1 s for the mechanical workings.
pub const DEFAULT_ACCELERATOR_DELAY_S: f64 = 1.0;
/// Reliable Bulletin 338: B1 accelerator on a DDX-LP valve, 10 s.
pub const DEFAULT_ACCELERATOR_TIME_S: f64 = 10.0;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tyco_table_b_takes_the_row_at_or_above_the_static_pressure() {
        // 100 psi static → 25 psi; 101 psi → the 120 psi row, 30 psi.
        let at = |psi: f64| DryValve::TycoDpv1.minimum_air(psi * BAR_PER_PSI);
        assert!((at(100.0).gauge_bar / BAR_PER_PSI - 25.0).abs() < 1e-9);
        assert!((at(101.0).gauge_bar / BAR_PER_PSI - 30.0).abs() < 1e-9);
        assert!((at(5.0).gauge_bar / BAR_PER_PSI - 10.0).abs() < 1e-9);
        let beyond = at(260.0);
        assert!(beyond.beyond_table);
        assert!((beyond.gauge_bar / BAR_PER_PSI - 60.0).abs() < 1e-9);
        // The metric sheet's 6.9 bar row is the 100 psi row.
        let metric = DryValve::TycoDpv1.minimum_air(6.9);
        assert!((metric.gauge_bar - 1.72).abs() < 0.01, "{metric:?}");
    }

    #[test]
    fn generic_air_is_twenty_psi_above_the_trip_pressure() {
        // Viking manual example style: 64 psi / 5.5 + 20 psi.
        let air = DryValve::Generic.minimum_air(64.0 * BAR_PER_PSI);
        assert!((air.gauge_bar / BAR_PER_PSI - (64.0 / 5.5 + 20.0)).abs() < 1e-9);
    }

    #[test]
    fn ddx_lp_ratio_follows_bulletin_338() {
        // Bulletin 338 table: 100 psi (6.9 bar) → 10, 250 psi (17.2 bar) → 18.
        assert!((DryValve::ReliableDdxLp.trip_ratio(6.9) - 9.6).abs() < 0.05);
        assert!((DryValve::ReliableDdxLp.trip_ratio(17.2) - 17.95).abs() < 0.05);
        assert!((DryValve::VikingG.trip_ratio(5.0) - 5.75).abs() < 1e-12);
    }

    #[test]
    fn dialog_indices_round_trip() {
        for valve in DryValve::ALL {
            assert_eq!(DryValve::from_index(valve.index()), valve);
        }
        for method in AcceleratorMethod::ALL {
            assert_eq!(AcceleratorMethod::from_index(method.index()), method);
        }
    }
}
