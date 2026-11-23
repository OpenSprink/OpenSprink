//! Foam extinguishing systems (Schaumlöschanlagen): proportioning and
//! concentrate sizing.
//!
//! Foam can be modelled as a friction toggle (`SchaumLoeschAnlage` — calculate
//! according to Darcy–Weisbach); the `Anlagenart = 7` foam type and the premix power-law
//! fluid are also supported. The proportioner, mixing ratio,
//! concentrate tank and foam-pump checks are **expert requirements**; only the
//! concentrate line is constrained by VdS CEA 4001 (F-12 / P-23).
//!
//! # Units
//! Flow l/min, volume l, time min, pressure bar, temperature °C, length m,
//! diameter mm, NPSH m. The model keeps SI quantities ([`Length`], [`crate::units::Flow`]);
//! the foam sizing helper works in the display units the inputs use.
//!
//! # Mixing-ratio convention
//! The sources give the ratio but not the convention (`§C.4`). This model uses
//! the industry convention **volume concentrate / volume solution**:
//! `Q_conc = Q_solution · ratio` and `V_conc = Q_conc · t`. `Q_solution` is the
//! solved foam-solution discharge (the hydraulic result), so no `1/(1−ratio)`
//! water correction is applied.

use serde::{Deserialize, Serialize};

use crate::premix::{NonNewtonianCorrection, PremixRef};
use crate::units::Length;

/// Foam proportioner type (Zumischsystem).
///
/// The program does not model the proportioner; its pressure
/// figures are project inputs from the manufacturer's data sheet,
/// not constants invented here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ProportionerType {
    /// Inline / venturi proportioner (Zumischventuri).
    #[default]
    Inline,
    /// Balanced-pressure proportioner (Druckausgleich-Zumischer).
    BalancedPressure,
    /// Bladder tank (Druckbehälter / Blasenspeicher).
    BladderTank,
    /// Pump proportioner (Zumischpumpe).
    Pump,
}

impl ProportionerType {
    /// All types in dialog order.
    pub const ALL: [Self; 4] = [
        Self::Inline,
        Self::BalancedPressure,
        Self::BladderTank,
        Self::Pump,
    ];

    /// Dialog / report label.
    pub fn label(self) -> &'static str {
        match self {
            Self::Inline => "Inline / venturi (Zumischventuri)",
            Self::BalancedPressure => "Balanced pressure (Druckausgleich)",
            Self::BladderTank => "Bladder tank (Druckbehälter)",
            Self::Pump => "Pump proportioner (Zumischpumpe)",
        }
    }

    /// Position in [`Self::ALL`].
    pub fn index(self) -> usize {
        Self::ALL
            .iter()
            .position(|kind| *kind == self)
            .unwrap_or_default()
    }

    /// Type from a choice index; unknown falls back to inline.
    pub fn from_index(index: usize) -> Self {
        Self::ALL.get(index).copied().unwrap_or_default()
    }

    /// Whether the foam pump NPSH check (VdS P-23.3) applies.
    pub fn has_foam_pump(self) -> bool {
        matches!(self, Self::Pump | Self::BladderTank)
    }
}

/// Material of the concentrate line; VdS F-12 gives the absolute roughness.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ConcentrateLineMaterial {
    /// Steel, k = 0.5 mm (VdS CEA 4001 F-12).
    #[default]
    Steel,
    /// Stainless steel, k = 0.05 mm (VdS CEA 4001 F-12).
    Stainless,
}

impl ConcentrateLineMaterial {
    /// All materials in dialog order.
    pub const ALL: [Self; 2] = [Self::Steel, Self::Stainless];

    /// Dialog / report label.
    pub fn label(self) -> &'static str {
        match self {
            Self::Steel => "Steel, k = 0.5 mm",
            Self::Stainless => "Stainless steel, k = 0.05 mm",
        }
    }

    /// Absolute roughness k as a length (VdS CEA 4001 F-12).
    pub fn roughness(self) -> Length {
        match self {
            Self::Steel => Length::from_mm(0.5),
            Self::Stainless => Length::from_mm(0.05),
        }
    }

    /// Position in [`Self::ALL`].
    pub fn index(self) -> usize {
        Self::ALL
            .iter()
            .position(|kind| *kind == self)
            .unwrap_or_default()
    }

    /// Material from a choice index; unknown falls back to steel.
    pub fn from_index(index: usize) -> Self {
        Self::ALL.get(index).copied().unwrap_or_default()
    }
}

/// A concentrate-line section (VdS P-23.1: size for Qmax).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConcentrateLine {
    /// Developed length L in m.
    pub length_m: f64,
    /// Inner diameter d in mm.
    pub inner_diameter_mm: f64,
    /// Pipe material (sets k).
    pub material: ConcentrateLineMaterial,
}

impl ConcentrateLine {
    /// New section (L in m, d in mm, material).
    pub fn new(length_m: f64, inner_diameter_mm: f64, material: ConcentrateLineMaterial) -> Self {
        Self {
            length_m,
            inner_diameter_mm,
            material,
        }
    }
}

/// Foam-pump NPSH data (VdS P-23.3: actual NPSH ≥ required NPSH + 1 m).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct FoamPump {
    /// NPSH required by the pump in m.
    pub npsh_required_m: f64,
    /// NPSH actually available at the pump in m.
    pub npsh_actual_m: f64,
}

/// Project foam data (Schaumlöschanlage).
///
/// Stored in [`ProjectHeader::foam`](crate::ProjectHeader::foam); every field
/// is optional at the project level (`None` = not a foam project).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FoamData {
    /// Selected premix fluid and its fitted power-law coefficients.
    #[serde(default)]
    pub premix: Option<PremixRef>,
    /// Proportioner type.
    #[serde(default)]
    pub proportioner: ProportionerType,
    /// Concentrate product (Schaummittel-Produkt, free text; e.g. the premix
    /// product name without the temperature suffix).
    #[serde(default)]
    pub concentrate_product: String,
    /// Mixing ratio in percent (Zumischrate; 3 %, 3.9 %, 3 %×3 % …).
    #[serde(default)]
    pub mixing_ratio_percent: f64,
    /// Usable concentrate tank volume in l (Nutzvolumen des Schaummittelbehälters).
    #[serde(default)]
    pub tank_usable_volume_l: f64,
    /// Lowest expected concentrate temperature in °C (VdS P-23.2/P-23.4 use
    /// the viscosity at this temperature).
    #[serde(default)]
    pub lowest_temperature_c: f64,
    /// Operating time of the foam system in min (Auslegungsdauer).
    #[serde(default)]
    pub operating_time_min: f64,
    /// Additional concentrate reserve on top of `V = Q_conc·t` in percent.
    ///
    /// VdS CEA 4001 P-23 does not fix a percentage; the value is a project
    /// input (default 0 %) so the tank check follows the designer's basis.
    #[serde(default)]
    pub reserve_percent: f64,
    /// Kinematic viscosity of the concentrate at `lowest_temperature_c` in
    /// mm²/s (VdS P-23.2).
    #[serde(default)]
    pub concentrate_viscosity_mm2_s: f64,
    /// Proportioner pressure loss stated by the manufacturer in bar.
    #[serde(default)]
    pub proportioner_pressure_loss_bar: f64,
    /// Minimum inlet pressure required by the proportioner in bar.
    #[serde(default)]
    pub proportioner_min_inlet_pressure_bar: f64,
    /// Concentrate line data, when the model knows the line.
    #[serde(default)]
    pub concentrate_line: Option<ConcentrateLine>,
    /// Foam-pump NPSH data, when a foam pump is used.
    #[serde(default)]
    pub foam_pump: Option<FoamPump>,
    /// Non-Newtonian correction method used for the power-law fluid.
    #[serde(default)]
    pub correction: NonNewtonianCorrection,
}

impl Default for FoamData {
    fn default() -> Self {
        Self {
            premix: None,
            proportioner: ProportionerType::default(),
            concentrate_product: String::new(),
            mixing_ratio_percent: 3.0,
            tank_usable_volume_l: 0.0,
            lowest_temperature_c: 5.0,
            operating_time_min: 0.0,
            reserve_percent: 0.0,
            concentrate_viscosity_mm2_s: 0.0,
            proportioner_pressure_loss_bar: 0.0,
            proportioner_min_inlet_pressure_bar: 0.0,
            concentrate_line: None,
            foam_pump: None,
            correction: NonNewtonianCorrection::None,
        }
    }
}

/// Computed foam sizing figures for one solved solution flow.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FoamSizing {
    /// Foam-solution flow Q_sol in l/min (the solved discharge).
    pub solution_flow_l_min: f64,
    /// Mixing ratio in percent.
    pub mixing_ratio_percent: f64,
    /// Concentrate flow `Q_conc = Q_sol · ratio` in l/min.
    pub concentrate_flow_l_min: f64,
    /// Required concentrate volume `V = Q_conc · t` in l (without reserve).
    pub concentrate_volume_l: f64,
    /// Reserve volume `V · reserve%` in l.
    pub reserve_volume_l: f64,
    /// Required volume including reserve in l.
    pub required_volume_l: f64,
    /// Usable tank volume in l (0 = not set).
    pub tank_usable_volume_l: f64,
    /// Tank utilisation `required / usable · 100` in percent; `None` when the
    /// tank volume is not set.
    pub tank_utilisation_percent: Option<f64>,
    /// `true` when the usable tank volume covers the required volume; `None`
    /// when the tank volume is not set.
    pub tank_sufficient: Option<bool>,
    /// NPSH actual/required/reserve in m, when a foam pump is configured.
    pub npsh: Option<NpshCheck>,
    /// Minimum concentrate-line pressure loss in bar, when the line is known.
    /// Computed by the plugin with VdS F-12 at the lowest temperature.
    pub concentrate_line_loss_bar: Option<f64>,
}

/// Foam-pump NPSH check (VdS P-23.3).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NpshCheck {
    /// Required NPSH in m.
    pub required_m: f64,
    /// Available NPSH in m.
    pub actual_m: f64,
    /// Required margin added by VdS P-23.3 (1 m).
    pub margin_m: f64,
    /// `actual − required − margin` in m; ≥ 0 passes.
    pub reserve_m: f64,
}

impl NpshCheck {
    /// Whether the check passes.
    pub fn passes(&self) -> bool {
        self.reserve_m >= 0.0
    }
}

/// VdS P-23.3 required NPSH margin in m.
pub const NPSH_MARGIN_M: f64 = 1.0;

impl FoamData {
    /// Compute the concentrate figures for a solution flow in l/min.
    ///
    /// `Q_conc = Q_sol · ratio/100`, `V = Q_conc · t`, plus the configured
    /// reserve. Negative or non-finite flows yield zero.
    pub fn sizing(&self, solution_flow_l_min: f64) -> FoamSizing {
        let solution = if solution_flow_l_min.is_finite() && solution_flow_l_min > 0.0 {
            solution_flow_l_min
        } else {
            0.0
        };
        let ratio = if self.mixing_ratio_percent.is_finite() && self.mixing_ratio_percent > 0.0 {
            self.mixing_ratio_percent
        } else {
            0.0
        };
        let concentrate_flow_l_min = solution * ratio / 100.0;
        let duration = if self.operating_time_min.is_finite() && self.operating_time_min > 0.0 {
            self.operating_time_min
        } else {
            0.0
        };
        let concentrate_volume_l = concentrate_flow_l_min * duration;
        let reserve_percent = if self.reserve_percent.is_finite() && self.reserve_percent > 0.0 {
            self.reserve_percent
        } else {
            0.0
        };
        let reserve_volume_l = concentrate_volume_l * reserve_percent / 100.0;
        let required_volume_l = concentrate_volume_l + reserve_volume_l;
        let (tank_utilisation_percent, tank_sufficient) =
            if self.tank_usable_volume_l.is_finite() && self.tank_usable_volume_l > 0.0 {
                let utilisation = required_volume_l / self.tank_usable_volume_l * 100.0;
                (
                    Some(utilisation),
                    Some(required_volume_l <= self.tank_usable_volume_l),
                )
            } else {
                (None, None)
            };
        let npsh = self.foam_pump.map(|pump| {
            let reserve = pump.npsh_actual_m - pump.npsh_required_m - NPSH_MARGIN_M;
            NpshCheck {
                required_m: pump.npsh_required_m,
                actual_m: pump.npsh_actual_m,
                margin_m: NPSH_MARGIN_M,
                reserve_m: reserve,
            }
        });
        FoamSizing {
            solution_flow_l_min: solution,
            mixing_ratio_percent: ratio,
            concentrate_flow_l_min,
            concentrate_volume_l,
            reserve_volume_l,
            required_volume_l,
            tank_usable_volume_l: self.tank_usable_volume_l,
            tank_utilisation_percent,
            tank_sufficient,
            npsh,
            concentrate_line_loss_bar: None,
        }
    }

    /// Validation problems of the foam block (empty = valid).
    pub fn validate(&self) -> Vec<String> {
        let mut problems = Vec::new();
        if !self.mixing_ratio_percent.is_finite()
            || self.mixing_ratio_percent <= 0.0
            || self.mixing_ratio_percent > 100.0
        {
            problems.push(format!(
                "mixing ratio must be > 0 and ≤ 100 % (got {})",
                self.mixing_ratio_percent
            ));
        }
        if !self.operating_time_min.is_finite() || self.operating_time_min < 0.0 {
            problems.push(format!(
                "operating time must be ≥ 0 min (got {})",
                self.operating_time_min
            ));
        }
        if !self.tank_usable_volume_l.is_finite() || self.tank_usable_volume_l < 0.0 {
            problems.push(format!(
                "usable tank volume must be ≥ 0 l (got {})",
                self.tank_usable_volume_l
            ));
        }
        if !self.lowest_temperature_c.is_finite() {
            problems.push("lowest temperature must be finite °C".to_string());
        }
        if !self.reserve_percent.is_finite() || self.reserve_percent < 0.0 {
            problems.push(format!(
                "reserve must be ≥ 0 % (got {})",
                self.reserve_percent
            ));
        }
        if !self.concentrate_viscosity_mm2_s.is_finite() || self.concentrate_viscosity_mm2_s < 0.0 {
            problems.push(format!(
                "concentrate viscosity must be ≥ 0 mm²/s (got {})",
                self.concentrate_viscosity_mm2_s
            ));
        }
        if let Some(line) = &self.concentrate_line {
            if !(line.length_m.is_finite() && line.length_m >= 0.0) {
                problems.push(format!(
                    "concentrate line length must be ≥ 0 m (got {})",
                    line.length_m
                ));
            }
            if !(line.inner_diameter_mm.is_finite() && line.inner_diameter_mm > 0.0) {
                problems.push(format!(
                    "concentrate line inner diameter must be > 0 mm (got {})",
                    line.inner_diameter_mm
                ));
            }
        }
        if let Some(pump) = &self.foam_pump {
            if !pump.npsh_required_m.is_finite() || !pump.npsh_actual_m.is_finite() {
                problems.push("foam-pump NPSH values must be finite m".to_string());
            }
        }
        problems
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Hand case: 1000 l/min solution, 3 %, 10 min → 30 l/min, 300 l.
    #[test]
    fn concentrate_figures_match_the_hand_calculation() {
        let foam = FoamData {
            mixing_ratio_percent: 3.0,
            operating_time_min: 10.0,
            tank_usable_volume_l: 400.0,
            reserve_percent: 10.0,
            ..FoamData::default()
        };
        let sizing = foam.sizing(1000.0);
        assert!((sizing.concentrate_flow_l_min - 30.0).abs() < 1e-12);
        assert!((sizing.concentrate_volume_l - 300.0).abs() < 1e-12);
        assert!((sizing.reserve_volume_l - 30.0).abs() < 1e-12);
        assert!((sizing.required_volume_l - 330.0).abs() < 1e-12);
        assert_eq!(sizing.tank_sufficient, Some(true));
        assert!((sizing.tank_utilisation_percent.expect("tank set") - 82.5).abs() < 1e-12);
        assert!(sizing.npsh.is_none());
    }

    #[test]
    fn under_sized_tank_and_npsh_fail() {
        let foam = FoamData {
            mixing_ratio_percent: 3.9,
            operating_time_min: 60.0,
            tank_usable_volume_l: 100.0,
            foam_pump: Some(FoamPump {
                npsh_required_m: 3.0,
                npsh_actual_m: 3.9,
            }),
            ..FoamData::default()
        };
        let sizing = foam.sizing(500.0);
        assert_eq!(sizing.tank_sufficient, Some(false));
        let npsh = sizing.npsh.expect("pump configured");
        assert!((npsh.reserve_m - (-0.1)).abs() < 1e-12);
        assert!(!npsh.passes());
    }

    #[test]
    fn validation_rejects_impossible_inputs() {
        let foam = FoamData {
            mixing_ratio_percent: 0.0,
            concentrate_line: Some(ConcentrateLine::new(
                -1.0,
                0.0,
                ConcentrateLineMaterial::Steel,
            )),
            ..FoamData::default()
        };
        let problems = foam.validate();
        assert_eq!(problems.len(), 3, "{problems:?}");
    }
}
