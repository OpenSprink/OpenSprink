//! Physical quantities (Maßeinheiten) with exact unit conversions.
//!
//! SI base units are stored internally: **Pa**, **m³/s**, **m**, **kg/m³**, **m²/s**.
//! Every conversion constant is exact (it follows from the unit definition) and cites
//! its source. All types are `serde`-transparent, so a [`Pressure`] serializes as a
//! bare `f64` in pascals.
//!
//! Constructors are named `from_<unit>` and getters after the unit itself
//! (`Pressure::from_bar(3.0)` / `p.bar()`), because Rust cannot define an
//! associated function and a method with the same name (E0592).

use serde::{Deserialize, Serialize};

// ---------------------------------------------------------------------------
// Exact conversion constants
// ---------------------------------------------------------------------------

/// 1 bar = 100 000 Pa exactly (definition of the bar; NIST SP 811 §5).
pub const PA_PER_BAR: f64 = 100_000.0;

/// 1 kPa = 1 000 Pa exactly (SI prefix; NIST SP 811 §5).
pub const PA_PER_KPA: f64 = 1_000.0;

/// 1 psi = 1 lbf/in² = 4.4482216152605 N / (0.0254 m)² = 6894.757293168361 Pa
/// (NIST SP 811: 1 lbf = 0.45359237 kg × 9.80665 m/s², 1 in = 0.0254 m, both exact).
pub const PA_PER_PSI: f64 = 6894.757293168361;

/// 1 mwc (meters water column, m H₂O) = ρ·g·h = 1000 kg/m³ × 9.80665 m/s² × 1 m
/// = 9806.65 Pa (standard gravity per ISO 80000-3 / NIST SP 811; water density
/// 1000 kg/m³). The `0.0981` bar/m hydraulics profile uses g = 9.81 and is a
/// separate profile value, not this conversion.
pub const PA_PER_MWC: f64 = 9806.65;

/// The historical static-head coefficient, **bar per metre** of water column:
/// `0.0981` (g = 9.81 m/s²). One constant for every plugin output that
/// converts a tank level or pump head; the solver profile
/// uses the same value (`spri_hydraulics::CompatProfile::static_head_bar_per_m`).
/// Exact SI conversion: [`PA_PER_MWC`] (`0.0980665` bar/m).
pub const HEAD_BAR_PER_M: f64 = 0.0981;

/// 1 m³/s = 60 000 l/min exactly (60 s/min × 1000 l/m³).
pub const L_MIN_PER_M3_S: f64 = 60_000.0;

/// 1 gpm (US liquid gallon per minute) = 3.785411784 L/min ÷ 60 s
/// = 6.30901964 × 10⁻⁵ m³/s exactly as a decimal (US liquid gallon = 231 in³
/// = 3.785411784 L, NIST SP 811).
pub const M3_S_PER_GPM: f64 = 6.309019_64e-5;

/// 1 m = 1000 mm exactly (SI prefix).
pub const MM_PER_M: f64 = 1000.0;

/// 1 ft = 0.3048 m exactly (international yard and pound agreement, 1959).
pub const M_PER_FT: f64 = 0.3048;

/// 1 in = 0.0254 m exactly (definition of the inch, NIST SP 811).
pub const M_PER_INCH: f64 = 0.0254;

/// 1 mm²/s = 1 × 10⁻⁶ m²/s exactly (SI prefix).
pub const M2_S_PER_MM2_S: f64 = 1.0e-6;

// ---------------------------------------------------------------------------
// Pressure
// ---------------------------------------------------------------------------

/// Pressure (Druck), stored in pascals (Pa).
#[derive(Debug, Clone, Copy, PartialEq, PartialOrd, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Pressure(f64);

impl Pressure {
    /// Zero pressure (Pa).
    pub fn zero() -> Self {
        Self(0.0)
    }

    /// Pressure from pascals (Pa).
    pub fn from_pa(pa: f64) -> Self {
        Self(pa)
    }

    /// Value in pascals (Pa).
    pub fn pa(self) -> f64 {
        self.0
    }

    /// Pressure from bar (1 bar = 100 000 Pa, NIST SP 811 §5).
    pub fn from_bar(bar: f64) -> Self {
        Self(bar * PA_PER_BAR)
    }

    /// Value in bar.
    pub fn bar(self) -> f64 {
        self.0 / PA_PER_BAR
    }

    /// Pressure from kilopascals (kPa).
    pub fn from_kpa(kpa: f64) -> Self {
        Self(kpa * PA_PER_KPA)
    }

    /// Value in kilopascals (kPa).
    pub fn kpa(self) -> f64 {
        self.0 / PA_PER_KPA
    }

    /// Pressure from pounds per square inch (psi = lbf/in²).
    pub fn from_psi(psi: f64) -> Self {
        Self(psi * PA_PER_PSI)
    }

    /// Value in pounds per square inch (psi).
    pub fn psi(self) -> f64 {
        self.0 / PA_PER_PSI
    }

    /// Pressure from meters water column (mwc, m H₂O; ρ = 1000 kg/m³, g = 9.80665 m/s²).
    pub fn from_mwc(meters: f64) -> Self {
        Self(meters * PA_PER_MWC)
    }

    /// Value in meters water column (mwc).
    pub fn mwc(self) -> f64 {
        self.0 / PA_PER_MWC
    }
}

// ---------------------------------------------------------------------------
// Flow
// ---------------------------------------------------------------------------

/// Volume flow rate (Volumenstrom), stored in cubic meters per second (m³/s).
#[derive(Debug, Clone, Copy, PartialEq, PartialOrd, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Flow(f64);

impl Flow {
    /// Zero flow (no discharge).
    pub fn zero() -> Self {
        Self(0.0)
    }

    /// Flow from m³/s.
    pub fn from_m3_s(m3_s: f64) -> Self {
        Self(m3_s)
    }

    /// Value in m³/s.
    pub fn m3_s(self) -> f64 {
        self.0
    }

    /// Flow from litres per minute (l/min; 1 m³/s = 60 000 l/min).
    pub fn from_l_min(l_min: f64) -> Self {
        Self(l_min / L_MIN_PER_M3_S)
    }

    /// Value in litres per minute (l/min).
    pub fn l_min(self) -> f64 {
        self.0 * L_MIN_PER_M3_S
    }

    /// Flow from US gallons per minute (gpm; 1 gpm = 6.30901964 × 10⁻⁵ m³/s).
    pub fn from_gpm(gpm: f64) -> Self {
        Self(gpm * M3_S_PER_GPM)
    }

    /// Value in US gallons per minute (gpm).
    pub fn gpm(self) -> f64 {
        self.0 / M3_S_PER_GPM
    }
}

// ---------------------------------------------------------------------------
// Length
// ---------------------------------------------------------------------------

/// Length / distance (Länge), stored in meters (m). Also used for elevations
/// (Höhe) and diameters (Durchmesser), which are lengths.
#[derive(Debug, Clone, Copy, PartialEq, PartialOrd, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Length(f64);

impl Length {
    /// Zero length.
    pub fn zero() -> Self {
        Self(0.0)
    }

    /// Length from meters (m).
    pub fn from_m(m: f64) -> Self {
        Self(m)
    }

    /// Value in meters (m).
    pub fn m(self) -> f64 {
        self.0
    }

    /// Length from millimeters (mm; 1 m = 1000 mm).
    pub fn from_mm(mm: f64) -> Self {
        Self(mm / MM_PER_M)
    }

    /// Value in millimeters (mm).
    pub fn mm(self) -> f64 {
        self.0 * MM_PER_M
    }

    /// Length from feet (ft; 1 ft = 0.3048 m, 1959 international yard/lb agreement).
    pub fn from_ft(ft: f64) -> Self {
        Self(ft * M_PER_FT)
    }

    /// Value in feet (ft).
    pub fn ft(self) -> f64 {
        self.0 / M_PER_FT
    }

    /// Length from inches (in; 1 in = 0.0254 m).
    pub fn from_inch(inch: f64) -> Self {
        Self(inch * M_PER_INCH)
    }

    /// Value in inches (in).
    pub fn inch(self) -> f64 {
        self.0 / M_PER_INCH
    }
}

// ---------------------------------------------------------------------------
// Density
// ---------------------------------------------------------------------------

/// Mass density (Dichte) ρ, stored in kilograms per cubic meter (kg/m³)
/// (e.g. water = 1000 kg/m³, `fluidDichte` in the exchange files).
#[derive(Debug, Clone, Copy, PartialEq, PartialOrd, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Density(f64);

impl Density {
    /// Density from kg/m³.
    pub fn from_kg_m3(kg_m3: f64) -> Self {
        Self(kg_m3)
    }

    /// Value in kg/m³.
    pub fn kg_m3(self) -> f64 {
        self.0
    }
}

// ---------------------------------------------------------------------------
// Viscosity
// ---------------------------------------------------------------------------

/// **Kinematic** viscosity (kinematische Viskosität) ν, stored in m²/s.
///
/// The input files store kinematic viscosity in mm²/s
/// (`viskositaet`; water default 1.5658004880130292 mm²/s); use
/// [`Viscosity::mm2_s`] to convert at that boundary.
#[derive(Debug, Clone, Copy, PartialEq, PartialOrd, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Viscosity(f64);

impl Viscosity {
    /// Kinematic viscosity from m²/s.
    pub fn from_m2_s(m2_s: f64) -> Self {
        Self(m2_s)
    }

    /// Value in m²/s.
    pub fn m2_s(self) -> f64 {
        self.0
    }

    /// Kinematic viscosity from mm²/s (the legacy unit).
    pub fn from_mm2_s(mm2_s: f64) -> Self {
        Self(mm2_s * M2_S_PER_MM2_S)
    }

    /// Value in mm²/s (the legacy unit).
    pub fn mm2_s(self) -> f64 {
        self.0 / M2_S_PER_MM2_S
    }
}

// ---------------------------------------------------------------------------
// Arithmetic
// ---------------------------------------------------------------------------

/// Operators for the signed quantities [`Pressure`], [`Flow`] and [`Length`]:
/// `+ - * /` with Self and scalars, negation, compound assignment, `Sum` and
/// `abs()`. Ratios (`Self / Self`) are plain `f64`.
macro_rules! impl_quantity_ops {
    ($ty:ident) => {
        impl std::ops::Add for $ty {
            type Output = $ty;
            fn add(self, rhs: $ty) -> $ty {
                $ty(self.0 + rhs.0)
            }
        }
        impl std::ops::Sub for $ty {
            type Output = $ty;
            fn sub(self, rhs: $ty) -> $ty {
                $ty(self.0 - rhs.0)
            }
        }
        impl std::ops::Neg for $ty {
            type Output = $ty;
            fn neg(self) -> $ty {
                $ty(-self.0)
            }
        }
        impl std::ops::Mul<f64> for $ty {
            type Output = $ty;
            fn mul(self, factor: f64) -> $ty {
                $ty(self.0 * factor)
            }
        }
        impl std::ops::Div<f64> for $ty {
            type Output = $ty;
            fn div(self, factor: f64) -> $ty {
                $ty(self.0 / factor)
            }
        }
        /// Dividing two quantities yields their dimensionless ratio.
        impl std::ops::Div<$ty> for $ty {
            type Output = f64;
            fn div(self, rhs: $ty) -> f64 {
                self.0 / rhs.0
            }
        }
        impl std::ops::AddAssign for $ty {
            fn add_assign(&mut self, rhs: $ty) {
                self.0 += rhs.0;
            }
        }
        impl std::ops::SubAssign for $ty {
            fn sub_assign(&mut self, rhs: $ty) {
                self.0 -= rhs.0;
            }
        }
        impl std::iter::Sum for $ty {
            fn sum<I: Iterator<Item = $ty>>(iter: I) -> $ty {
                $ty(iter.map(|v| v.0).sum())
            }
        }
        impl<'a> std::iter::Sum<&'a $ty> for $ty {
            fn sum<I: Iterator<Item = &'a $ty>>(iter: I) -> $ty {
                $ty(iter.map(|v| v.0).sum())
            }
        }
        impl $ty {
            /// Absolute value of the quantity.
            pub fn abs(self) -> $ty {
                $ty(self.0.abs())
            }
        }
    };
}

impl_quantity_ops!(Pressure);
impl_quantity_ops!(Flow);
impl_quantity_ops!(Length);

/// Scalar scaling only for the inherently positive quantities [`Density`]
/// and [`Viscosity`] (`ρ · c`, `ν / c`).
macro_rules! impl_scale_ops {
    ($ty:ident) => {
        impl std::ops::Mul<f64> for $ty {
            type Output = $ty;
            fn mul(self, factor: f64) -> $ty {
                $ty(self.0 * factor)
            }
        }
        impl std::ops::Div<f64> for $ty {
            type Output = $ty;
            fn div(self, factor: f64) -> $ty {
                $ty(self.0 / factor)
            }
        }
    };
}

impl_scale_ops!(Density);
impl_scale_ops!(Viscosity);

// ---------------------------------------------------------------------------
// KFactor
// ---------------------------------------------------------------------------

/// Discharge coefficient K with its exponent n — the emitter law **Q = K · pⁿ**
/// (VdS CEA 4001 F-05).
///
/// Stored in **SI: K in m³/s per Paⁿ**, with n carried in the same value so K
/// and the exponent cannot drift apart.
/// Unit systems differ by standard: VdS/FM use metric l/min·barⁿ, NFPA uses
/// gpm·psiⁿ — convert at the boundary with
/// [`KFactor::from_l_min_bar`] / [`KFactor::l_min_bar`] or
/// [`KFactor::from_gpm_psi`] / [`KFactor::gpm_psi`].
///
/// # Conversion
/// From the two laws `Q[m³/s] = K_SI·p[Pa]ⁿ` and `Q[l/min] = K_metric·p[bar]ⁿ`
/// with `p[Pa] = 10⁵·p[bar]` and `Q[m³/s] = Q[l/min]/60 000`:
///
/// ```text
/// K_SI = K_metric · (1/60000) / (100000)^n
/// K_SI = K_us     · M3_S_PER_GPM / PA_PER_PSI^n        (gpm·psiⁿ form)
/// ```
///
/// (conversion constants from `units.rs`, all exact definitions).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct KFactor {
    /// Coefficient in m³/s per Pa^`exponent`.
    k_si: f64,
    /// Discharge exponent n — 0.5 typical sprinkler, 0.4 for Lechler nozzles.
    exponent: f64,
}

impl KFactor {
    /// K from its SI form: coefficient in m³/s per Paⁿ and exponent n.
    pub fn from_si(k_si: f64, exponent: f64) -> Self {
        Self { k_si, exponent }
    }

    /// SI coefficient (m³/s per Paⁿ).
    pub fn si(self) -> f64 {
        self.k_si
    }

    /// Discharge exponent n.
    pub fn exponent(self) -> f64 {
        self.exponent
    }

    /// K from the metric unit l/min·barⁿ (VdS/FM).
    ///
    /// K_SI = K_metric · (1/60000) / (100000)^n.
    pub fn from_l_min_bar(k_l_min_bar: f64, exponent: f64) -> Self {
        Self {
            k_si: k_l_min_bar * (1.0 / L_MIN_PER_M3_S) / PA_PER_BAR.powf(exponent),
            exponent,
        }
    }

    /// Value in the metric legacy unit l/min·barⁿ.
    pub fn l_min_bar(self) -> f64 {
        self.k_si * L_MIN_PER_M3_S * PA_PER_BAR.powf(self.exponent)
    }

    /// K from the US legacy unit gpm·psiⁿ (NFPA).
    ///
    /// K_SI = K_us · (m³/s per gpm) / (Pa per psi)^n.
    pub fn from_gpm_psi(k_gpm_psi: f64, exponent: f64) -> Self {
        Self {
            k_si: k_gpm_psi * M3_S_PER_GPM / PA_PER_PSI.powf(exponent),
            exponent,
        }
    }

    /// Value in the US legacy unit gpm·psiⁿ (NFPA).
    pub fn gpm_psi(self) -> f64 {
        self.k_si * PA_PER_PSI.powf(self.exponent) / M3_S_PER_GPM
    }
}

impl Default for KFactor {
    /// K = 80 l/min·barⁿ with n = 0.5 — the default when a record
    /// carries no K (`(K == 0) ? 80.0 : K`).
    fn default() -> Self {
        Self::from_l_min_bar(80.0, 0.5)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use approx::assert_relative_eq;

    #[test]
    fn pressure_conversions_are_exact() {
        assert_eq!(Pressure::from_bar(1.0).pa(), 100_000.0);
        assert_eq!(Pressure::from_kpa(1.0).pa(), 1_000.0);
        assert_eq!(Pressure::from_psi(1.0).pa(), 6894.757293168361);
        assert_eq!(Pressure::from_mwc(1.0).pa(), 9806.65);
        // Cross-unit exactness: 1 bar = 100 kPa.
        assert_eq!(Pressure::from_bar(1.0).kpa(), 100.0);
        // Getter round trips on exactly representable values.
        assert_eq!(Pressure::from_bar(2.5).bar(), 2.5);
        assert_eq!(Pressure::from_kpa(250.0).bar(), 2.5);
        assert_eq!(Pressure::from_psi(1.0).psi(), 1.0);
        assert_eq!(Pressure::from_mwc(10.0).mwc(), 10.0);
        // 1 atm = 101 325 Pa = 14.695948775513449 psi (definition).
        assert_relative_eq!(
            Pressure::from_psi(14.695948775513449).pa(),
            101_325.0,
            max_relative = 1e-12
        );
    }

    #[test]
    fn flow_conversions_are_exact() {
        assert_eq!(Flow::from_l_min(60_000.0).m3_s(), 1.0);
        assert_eq!(Flow::from_gpm(1.0).m3_s(), 6.309019_64e-5);
        assert_eq!(Flow::from_m3_s(1.0).l_min(), 60_000.0);
        // 1 gal = 3.785411784 L (exact) → 1 gpm = 1 gal/min, cross-checked via l/min.
        assert_relative_eq!(
            Flow::from_gpm(1.0).m3_s(),
            Flow::from_l_min(3.785411784).m3_s(),
            max_relative = 1e-15
        );
        assert_relative_eq!(Flow::from_l_min(1.0).l_min(), 1.0, max_relative = 1e-15);
        assert_eq!(Flow::zero().m3_s(), 0.0);
    }

    #[test]
    fn length_conversions_are_exact() {
        assert_eq!(Length::from_mm(1_000.0).m(), 1.0);
        assert_eq!(Length::from_ft(1.0).m(), 0.3048);
        assert_eq!(Length::from_inch(1.0).m(), 0.0254);
        assert_eq!(Length::from_m(3.0).mm(), 3_000.0);
        assert_eq!(Length::from_m(1.0).ft(), 1.0 / 0.3048);
        assert_eq!(Length::from_m(1.0).inch(), 1.0 / 0.0254);
        assert_eq!(Length::zero().m(), 0.0);
    }

    #[test]
    fn density_and_viscosity_conversions() {
        assert_eq!(Density::from_kg_m3(1000.0).kg_m3(), 1000.0);
        assert_eq!(Viscosity::from_mm2_s(1.0).m2_s(), 1.0e-6);
        // Water default (exact compatibility literal).
        let water = Viscosity::from_mm2_s(1.5658004880130292);
        assert_relative_eq!(water.mm2_s(), 1.5658004880130292, max_relative = 1e-15);
    }

    #[test]
    fn units_are_serde_transparent() {
        let json = serde_json::to_string(&Pressure::from_bar(3.0)).unwrap();
        assert_eq!(json, "300000.0");
        let back: Pressure = serde_json::from_str(&json).unwrap();
        assert_eq!(back, Pressure::from_bar(3.0));
    }

    #[test]
    fn pressure_arithmetic() {
        let a = Pressure::from_bar(3.0);
        let b = Pressure::from_bar(1.5);
        assert_eq!((a + b).bar(), 4.5);
        assert_eq!((a - b).bar(), 1.5);
        assert_eq!((-a).bar(), -3.0);
        assert_eq!((a * 2.0).bar(), 6.0);
        assert_eq!((a / 2.0).bar(), 1.5);
        assert_eq!(a / b, 2.0); // dimensionless ratio
        let mut c = a;
        c += b;
        assert_eq!(c.bar(), 4.5);
        c -= b;
        assert_eq!(c.bar(), 3.0);
        assert_eq!([a, b, b].iter().sum::<Pressure>().bar(), 6.0);
        assert_eq!([a, b, b].into_iter().sum::<Pressure>().bar(), 6.0);
        assert_eq!(Pressure::from_bar(-2.0).abs(), Pressure::from_bar(2.0));
    }

    #[test]
    fn flow_arithmetic() {
        let a = Flow::from_l_min(600.0);
        let b = Flow::from_l_min(300.0);
        assert_eq!((a + b).l_min(), 900.0);
        assert_eq!((a - b).l_min(), 300.0);
        assert_eq!((-b).l_min(), -300.0);
        assert_eq!((a * 0.5).l_min(), 300.0);
        assert_eq!((a / 2.0).l_min(), 300.0);
        assert_eq!(a / b, 2.0);
        let mut c = a;
        c += b;
        assert_eq!(c.l_min(), 900.0);
        c -= b;
        // (a + b) - b is not bit-exact in binary floats → relative compare.
        assert_relative_eq!(c.l_min(), 600.0, max_relative = 1e-15);
        assert_eq!([a, b].iter().sum::<Flow>().l_min(), 900.0);
        assert_eq!(Flow::from_l_min(-5.0).abs().l_min(), 5.0);
    }

    #[test]
    fn length_arithmetic() {
        let a = Length::from_m(4.0);
        let b = Length::from_m(1.0);
        assert_eq!((a + b).m(), 5.0);
        assert_eq!((a - b).m(), 3.0);
        assert_eq!((-a).m(), -4.0);
        assert_eq!((a * 3.0).m(), 12.0);
        assert_eq!((a / 2.0).m(), 2.0);
        assert_eq!(a / b, 4.0);
        let mut c = a;
        c += b;
        assert_eq!(c.m(), 5.0);
        c -= b;
        assert_eq!(c.m(), 4.0);
        assert_eq!([a, b, b].iter().sum::<Length>().m(), 6.0);
        assert_eq!(Length::from_m(-1.5).abs().m(), 1.5);
    }

    #[test]
    fn density_and_viscosity_scale_only() {
        let rho = Density::from_kg_m3(1000.0);
        assert_eq!((rho * 2.0).kg_m3(), 2000.0);
        assert_eq!((rho / 4.0).kg_m3(), 250.0);
        let nu = Viscosity::from_mm2_s(1.5);
        assert_eq!((nu * 2.0).mm2_s(), 3.0);
        assert_eq!((nu / 3.0).mm2_s(), 0.5);
    }

    #[test]
    fn kfactor_defaults_to_spri_calc_values() {
        let k = KFactor::default();
        assert_eq!(k.l_min_bar(), 80.0);
        assert_eq!(k.exponent(), 0.5);
    }

    #[test]
    fn kfactor_gpm_psi_to_l_min_bar() {
        // Acceptance figure: K = 5.6 gpm/psi^0.5 ≈ 80.6 l/min/bar^0.5.
        let k = KFactor::from_gpm_psi(5.6, 0.5);
        assert_relative_eq!(k.l_min_bar(), 80.6, max_relative = 0.01);
        // Exact chain (constants in this file): 5.6·M3_S_PER_GPM/sqrt(PA_PER_PSI)·60000·sqrt(1e5).
        assert_relative_eq!(k.l_min_bar(), 80.7312478412815, max_relative = 1e-12);
        assert_eq!(k.exponent(), 0.5);
        // The reverse: metric 80 → gpm/psi (the default K read in US units).
        assert_relative_eq!(
            KFactor::default().gpm_psi(),
            5.54927629609755,
            max_relative = 1e-12
        );
    }

    #[test]
    fn kfactor_roundtrips_all_units_and_exponents() {
        for n in [0.5, 0.4, 0.57] {
            for value in [1.0, 5.6, 80.0, 360.0] {
                let metric = KFactor::from_l_min_bar(value, n);
                assert_relative_eq!(metric.l_min_bar(), value, max_relative = 1e-12);
                assert_eq!(metric.exponent(), n);

                let us = KFactor::from_gpm_psi(value, n);
                assert_relative_eq!(us.gpm_psi(), value, max_relative = 1e-12);
                assert_eq!(us.exponent(), n);

                // Cross-unit consistency: metric → SI → US → SI → metric.
                let si = KFactor::from_si(metric.si(), n);
                assert_relative_eq!(si.l_min_bar(), value, max_relative = 1e-12);
            }
        }
        // Lechler n = 0.4 carries through the exponent field.
        let lechler = KFactor::from_l_min_bar(70.0, 0.4);
        assert_eq!(lechler.exponent(), 0.4);
    }

    #[test]
    fn kfactor_si_law_matches_legacy_law() {
        // Q = K·p^n must give the same flow in both unit systems.
        let k = KFactor::from_l_min_bar(80.0, 0.5);
        let p = Pressure::from_bar(1.0);
        let q_si = k.si() * p.pa().powf(k.exponent()); // m³/s
        let q_l_min = 80.0 * 1.0_f64.powf(0.5); // l/min at 1 bar
        assert_relative_eq!(q_si * 60_000.0, q_l_min, max_relative = 1e-12);
    }
}
