//! Premix (Schaummittel-Vormischung) fluids and the power-law fluid model.
//!
//! A premix is a foam concentrate already mixed with water at its design ratio;
//! `PREMIX.DAT` ships as a list of named fluids with density ρ and a series of
//! `(shear rate γ̇ [1/s], dynamic viscosity μ [Pa·s])` measured pairs.
//!
//! The power law `μ = K·γ̇^(n−1)` is fitted to those pairs in log–log space:
//! the slope
//! gives `n = 1 + slope`, the intercept `K = 10^intercept` in Pa·sⁿ; the
//! measured shear-rate range and R² are kept for the report. The fitted values
//! drive [`FrictionModel::PowerLaw`](crate::FrictionMethod) through
//! `spri-hydraulics` (Metzner–Reed).
//!
//! This module holds only the **model**; the built-in table lives in
//! `spri-catalog::premix`.

use serde::{Deserialize, Serialize};

/// One measured rheology point of a premix.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PremixPoint {
    /// Shear rate γ̇ in 1/s (`Vs_xx` in `PREMIX.DAT`).
    pub shear_rate_1_s: f64,
    /// Dynamic viscosity μ in Pa·s (`Vd_xx` in `PREMIX.DAT`).
    pub dynamic_viscosity_pa_s: f64,
}

impl PremixPoint {
    /// New point (γ̇ [1/s], μ [Pa·s]).
    pub fn new(shear_rate_1_s: f64, dynamic_viscosity_pa_s: f64) -> Self {
        Self {
            shear_rate_1_s,
            dynamic_viscosity_pa_s,
        }
    }
}

/// A premix fluid (`PREMIX_nn` record) with its measured rheology.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PremixFluid {
    /// Premix id (`ID` in `PREMIX.DAT`; the `PremixTableName` resolves to it).
    pub id: u32,
    /// Product / table name (`Name_0`), e.g. `Wasser 20°C` or
    /// `Fomtec Enviro USP 3,0% 20°`.
    pub name: String,
    /// Density ρ in kg/m³ (`Density`).
    pub density_kg_m3: f64,
    /// Measured `(γ̇, μ)` pairs (`Vs_nn`, `Vd_nn`).
    pub points: Vec<PremixPoint>,
}

/// Non-Newtonian correction method.
///
/// `none` is the plain Metzner–Reed law; `ATKF`/`IATKF`
/// are additional shear-rate corrections that are not yet modelled by
/// `spri-hydraulics`. The value is carried through the project and the report
/// so a file made with a corrected method is visibly marked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum NonNewtonianCorrection {
    /// No correction (`nnMethod = 0`).
    #[default]
    None,
    /// ATKF correction (`nnMethod = 1`).
    Atkf,
    /// IATKF correction (`nnMethod = 2`).
    Iatkf,
}

impl NonNewtonianCorrection {
    /// All methods in dialog order.
    pub const ALL: [Self; 3] = [Self::None, Self::Atkf, Self::Iatkf];

    /// Dialog / report label.
    pub fn label(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Atkf => "ATKF",
            Self::Iatkf => "IATKF",
        }
    }

    /// Position in [`Self::ALL`].
    pub fn index(self) -> usize {
        Self::ALL
            .iter()
            .position(|method| *method == self)
            .unwrap_or_default()
    }

    /// Method from a choice index; unknown falls back to `none`.
    pub fn from_index(index: usize) -> Self {
        Self::ALL.get(index).copied().unwrap_or_default()
    }
}

/// Result of the log–log power-law fit of a premix.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PowerLawFit {
    /// Flow-behaviour index `n` (dimensionless; `n = 1` is Newtonian).
    pub flow_index_n: f64,
    /// Consistency coefficient `K` in Pa·sⁿ.
    pub consistency_pa_s_n: f64,
    /// Coefficient of determination R² of the log–log fit.
    pub r_squared: f64,
    /// Smallest measured shear rate in 1/s.
    pub min_shear_rate_1_s: f64,
    /// Largest measured shear rate in 1/s.
    pub max_shear_rate_1_s: f64,
}

/// A premix selection stored on the project (the full point table stays in the
/// catalog; the fitted coefficients are copied so a saved project remains
/// self-describing).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PremixRef {
    /// Stored premix id (`PREMIX.DAT`).
    pub id: u32,
    /// Product / table name.
    pub name: String,
    /// Density ρ in kg/m³.
    pub density_kg_m3: f64,
    /// Fitted flow-behaviour index `n`.
    pub flow_index_n: f64,
    /// Fitted consistency coefficient `K` in Pa·sⁿ.
    pub consistency_pa_s_n: f64,
    /// R² of the fit.
    pub r_squared: f64,
    /// Measured shear-rate range in 1/s (`(min, max)`).
    pub shear_rate_range_1_s: (f64, f64),
    /// Non-Newtonian correction method.
    pub correction: NonNewtonianCorrection,
}

/// Errors of the power-law fit.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum PremixFitError {
    /// Fewer than two usable `(γ̇, μ)` pairs.
    #[error("a power-law fit needs at least two positive (shear rate, viscosity) pairs; got {0}")]
    NotEnoughPoints(usize),
    /// A pair has a non-positive or non-finite value.
    #[error(
        "invalid rheology point ({shear_rate_1_s}, {dynamic_viscosity_pa_s}); both must be > 0"
    )]
    InvalidPoint {
        /// Shear rate in 1/s.
        shear_rate_1_s: f64,
        /// Dynamic viscosity in Pa·s.
        dynamic_viscosity_pa_s: f64,
    },
    /// All shear rates are identical, so the slope is undefined.
    #[error("all measured shear rates are identical; the flow index cannot be fitted")]
    ConstantShearRate,
    /// The fitted flow index is outside the physical range `0 < n`.
    #[error("fitted flow-behaviour index n = {n} is not > 0")]
    NonPositiveIndex {
        /// Fitted `n`.
        n: f64,
    },
}

/// Fit `μ = K·γ̇^(n−1)` to `points` by least squares in log10 space.
///
/// `n = 1 + slope`, `K = 10^intercept` (the power-law convention). R² is the
/// usual coefficient of determination of the log–log line.
///
/// # Errors
/// [`PremixFitError`] for fewer than two points, non-positive values, a
/// constant shear rate or a non-positive fitted `n`.
pub fn fit_power_law(points: &[PremixPoint]) -> Result<PowerLawFit, PremixFitError> {
    let mut xs = Vec::with_capacity(points.len());
    let mut ys = Vec::with_capacity(points.len());
    for point in points {
        if !(point.shear_rate_1_s.is_finite()
            && point.shear_rate_1_s > 0.0
            && point.dynamic_viscosity_pa_s.is_finite()
            && point.dynamic_viscosity_pa_s > 0.0)
        {
            return Err(PremixFitError::InvalidPoint {
                shear_rate_1_s: point.shear_rate_1_s,
                dynamic_viscosity_pa_s: point.dynamic_viscosity_pa_s,
            });
        }
        xs.push(point.shear_rate_1_s.log10());
        ys.push(point.dynamic_viscosity_pa_s.log10());
    }
    if xs.len() < 2 {
        return Err(PremixFitError::NotEnoughPoints(xs.len()));
    }
    let count = xs.len() as f64;
    let mean_x = xs.iter().sum::<f64>() / count;
    let mean_y = ys.iter().sum::<f64>() / count;
    let mut sxx = 0.0;
    let mut sxy = 0.0;
    for (x, y) in xs.iter().zip(&ys) {
        sxx += (x - mean_x) * (x - mean_x);
        sxy += (x - mean_x) * (y - mean_y);
    }
    if sxx <= 0.0 {
        return Err(PremixFitError::ConstantShearRate);
    }
    let slope = sxy / sxx;
    let intercept = mean_y - slope * mean_x;
    let flow_index_n = 1.0 + slope;
    if !(flow_index_n.is_finite() && flow_index_n > 0.0) {
        return Err(PremixFitError::NonPositiveIndex { n: flow_index_n });
    }
    let consistency_pa_s_n = 10f64.powf(intercept);
    let mut ss_res = 0.0;
    let mut ss_tot = 0.0;
    for (x, y) in xs.iter().zip(&ys) {
        let predicted = intercept + slope * x;
        ss_res += (y - predicted) * (y - predicted);
        ss_tot += (y - mean_y) * (y - mean_y);
    }
    let r_squared = if ss_tot > 0.0 {
        1.0 - ss_res / ss_tot
    } else {
        1.0
    };
    let mut min_shear_rate_1_s = f64::INFINITY;
    let mut max_shear_rate_1_s = f64::NEG_INFINITY;
    for point in points {
        min_shear_rate_1_s = min_shear_rate_1_s.min(point.shear_rate_1_s);
        max_shear_rate_1_s = max_shear_rate_1_s.max(point.shear_rate_1_s);
    }
    Ok(PowerLawFit {
        flow_index_n,
        consistency_pa_s_n,
        r_squared,
        min_shear_rate_1_s,
        max_shear_rate_1_s,
    })
}

impl PremixFluid {
    /// Fit this fluid's measured pairs (see [`fit_power_law`]).
    ///
    /// # Errors
    /// [`PremixFitError`] when the pairs do not define a power law.
    pub fn power_law_fit(&self) -> Result<PowerLawFit, PremixFitError> {
        fit_power_law(&self.points)
    }

    /// Project record for this fluid with the given correction method.
    ///
    /// # Errors
    /// [`PremixFitError`] when the rheology cannot be fitted.
    pub fn reference(
        &self,
        correction: NonNewtonianCorrection,
    ) -> Result<PremixRef, PremixFitError> {
        let fit = self.power_law_fit()?;
        Ok(PremixRef {
            id: self.id,
            name: self.name.clone(),
            density_kg_m3: self.density_kg_m3,
            flow_index_n: fit.flow_index_n,
            consistency_pa_s_n: fit.consistency_pa_s_n,
            r_squared: fit.r_squared,
            shear_rate_range_1_s: (fit.min_shear_rate_1_s, fit.max_shear_rate_1_s),
            correction,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constant_viscosity_fits_newtonian() {
        let points = [
            PremixPoint::new(0.0001, 0.0015182),
            PremixPoint::new(10_000.0, 0.0015182),
        ];
        let fit = fit_power_law(&points).expect("fit");
        assert!((fit.flow_index_n - 1.0).abs() < 1e-12);
        assert!((fit.consistency_pa_s_n - 0.0015182).abs() < 1e-12);
        assert!((fit.r_squared - 1.0).abs() < 1e-12);
        assert_eq!(fit.min_shear_rate_1_s, 0.0001);
        assert_eq!(fit.max_shear_rate_1_s, 10_000.0);
    }

    #[test]
    fn synthetic_power_law_recovers_n_and_k() {
        // μ = 0.5·γ̇^(0.3−1) → n = 0.3, K = 0.5.
        let points: Vec<PremixPoint> = [1.0, 10.0, 100.0, 1000.0]
            .iter()
            .map(|shear| PremixPoint::new(*shear, 0.5 * shear.powf(-0.7)))
            .collect();
        let fit = fit_power_law(&points).expect("fit");
        assert!((fit.flow_index_n - 0.3).abs() < 1e-12);
        assert!((fit.consistency_pa_s_n - 0.5).abs() < 1e-10);
        assert!(fit.r_squared > 0.999_999);
    }

    #[test]
    fn rejects_invalid_input() {
        assert_eq!(
            fit_power_law(&[PremixPoint::new(1.0, 1.0)]),
            Err(PremixFitError::NotEnoughPoints(1))
        );
        assert!(matches!(
            fit_power_law(&[PremixPoint::new(0.0, 1.0), PremixPoint::new(1.0, 1.0)]),
            Err(PremixFitError::InvalidPoint { .. })
        ));
        assert_eq!(
            fit_power_law(&[PremixPoint::new(1.0, 1.0), PremixPoint::new(1.0, 2.0)]),
            Err(PremixFitError::ConstantShearRate)
        );
    }
}
