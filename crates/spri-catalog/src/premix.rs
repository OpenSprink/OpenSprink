//! Premix fluids offered by the plugin: water at three temperatures plus the
//! foam concentrates of the open premix files (`data/premix/*.toml`, each
//! value cited to the manufacturer's published sheet, see
//! [`crate::open_premix`]).
//!
//! Every fluid is a list of `(shear rate γ̇ [1/s], dynamic viscosity μ [Pa·s])`
//! points with a density; the points are fitted to the power law `n`/`K`
//! (see [`spri_model::premix::fit_power_law`]).
//!
//! # Reading the table
//! [`shipped_premix_fluids`] returns the table built once; [`premix_by_id`]
//! and [`premix_by_name`] look a fluid up by id / name.

use std::sync::OnceLock;

use spri_model::{NonNewtonianCorrection, PremixFluid, PremixPoint, PremixRef};

/// Water: `(id, name, density kg/m³, dynamic viscosity Pa·s)`, reference
/// values of the IAPWS 2008 formulation for liquid water at 0.1 MPa.
const WATER: [(u32, &str, f64, f64); 3] = [
    (1, "Water 5 °C", 999.97, 0.0015182),
    (2, "Water 10 °C", 999.70, 0.0013059),
    (3, "Water 20 °C", 998.21, 0.0010016),
];

/// The premix table (water, then the open products), built once. Water fits
/// as Newtonian (`n = 1`); most foam concentrates shear-thin (`n < 1`).
pub fn shipped_premix_fluids() -> &'static [PremixFluid] {
    static TABLE: OnceLock<Vec<PremixFluid>> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut fluids: Vec<PremixFluid> = WATER
            .iter()
            .map(|(id, name, density, viscosity)| PremixFluid {
                id: *id,
                name: (*name).to_string(),
                density_kg_m3: *density,
                points: vec![
                    PremixPoint::new(0.0001, *viscosity),
                    PremixPoint::new(10000.0, *viscosity),
                ],
            })
            .collect();
        fluids.extend(
            crate::open_premix::open_premix()
                .unwrap_or_default()
                .iter()
                .map(crate::open_premix::OpenPremix::fluid),
        );
        fluids
    })
}

/// Display names in table order (the design-basis picker).
pub fn premix_names() -> Vec<&'static str> {
    shipped_premix_fluids()
        .iter()
        .map(|fluid| fluid.name.as_str())
        .collect()
}

/// Look up a fluid by id (water 1–3, open products from
/// [`crate::open_premix::OPEN_PREMIX_ID_BASE`]).
pub fn premix_by_id(id: u32) -> Option<&'static PremixFluid> {
    shipped_premix_fluids().iter().find(|fluid| fluid.id == id)
}

/// Look up a fluid by its name.
pub fn premix_by_name(name: &str) -> Option<&'static PremixFluid> {
    shipped_premix_fluids()
        .iter()
        .find(|fluid| fluid.name == name)
}

/// Project reference (fitted `n`/`K`, density, shear range) for a fluid id.
///
/// # Errors
/// [`spri_model::PremixFitError`] when the table entry cannot be fitted.
pub fn premix_reference(
    id: u32,
    correction: NonNewtonianCorrection,
) -> Option<Result<PremixRef, spri_model::PremixFitError>> {
    premix_by_id(id).map(|fluid| fluid.reference(correction))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_holds_water_and_every_open_product_with_unique_ids() {
        let table = shipped_premix_fluids();
        let open = crate::open_premix::open_premix().expect("open premix");
        assert_eq!(table.len(), 3 + open.len());
        let mut ids: Vec<u32> = table.iter().map(|fluid| fluid.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), table.len(), "ids must be unique");
    }

    #[test]
    fn water_fits_newtonian() {
        let water = premix_by_id(3).expect("water 20 °C");
        let fit = water.power_law_fit().expect("fit");
        assert!((fit.flow_index_n - 1.0).abs() < 1e-12);
        assert!((fit.consistency_pa_s_n - 0.0010016).abs() < 1e-12);
        assert!(premix_reference(3, NonNewtonianCorrection::None).is_some());
    }
}
