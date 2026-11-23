//! Equivalent length of a reducer in a pump suction line.
//!
//! Source: VdS CEA 4001 suction-reducer table "Äquivalentlänge von
//! Reduzierungen in der Pumpensaugleitung" (equivalent length of reducers in
//! the pump suction line), metres of straight steel pipe at C = 120. The
//! printed value is for a reduction by **one** nominal size; a reduction by
//! two to five sizes multiplies it by 3.5 / 9.5 / 19 / 32 (the standard's
//! interpolation `1.75·n² − 2.75·n + 2`, which reproduces those factors, is
//! used beyond five). The length belongs to the pipe and nominal size
//! **before** the reduction. Reducers outside the suction line carry no
//! equivalent length (NFPA 13 28.2.4.8.1(10) and the VdS table price none).

/// DN → one-step reduction length (m), VdS CEA 4001 suction-reducer table.
const ONE_STEP_M: [(i32, f64); 8] = [
    (50, 3.3),
    (65, 5.0),
    (80, 5.0),
    (100, 7.0),
    (125, 9.0),
    (150, 11.0),
    (200, 15.0),
    (250, 19.0),
];

/// Nominal sizes counted as reduction steps (one step = the next size).
const DN_STEPS: [i32; 17] = [
    15, 20, 25, 32, 40, 50, 65, 80, 100, 125, 150, 200, 250, 300, 350, 400, 500,
];

/// Number of nominal-size steps from `larger_dn` down to `smaller_dn`
/// (`None` when either size is not a standard step or nothing is reduced).
pub fn reduction_steps(larger_dn: i32, smaller_dn: i32) -> Option<u32> {
    let large = DN_STEPS.iter().position(|dn| *dn == larger_dn)?;
    let small = DN_STEPS.iter().position(|dn| *dn == smaller_dn)?;
    (large > small).then(|| (large - small) as u32)
}

/// Multiplier for a reduction by `steps` nominal sizes (the VdS suction-reducer table footnote).
pub fn step_factor(steps: u32) -> f64 {
    match steps {
        0 => 0.0,
        1 => 1.0,
        2 => 3.5,
        3 => 9.5,
        4 => 19.0,
        5 => 32.0,
        n => {
            let n = f64::from(n);
            1.75 * n * n - 2.75 * n + 2.0
        }
    }
}

/// Equivalent length (m, C = 120) of a pump-suction reducer from
/// `upstream_dn` (the size before the reduction) down by `steps` sizes.
/// `None` when the VdS suction-reducer table prints no value for `upstream_dn`.
pub fn vds_suction_reducer_length_m(upstream_dn: i32, steps: u32) -> Option<f64> {
    let one_step = ONE_STEP_M
        .iter()
        .find(|(dn, _)| *dn == upstream_dn)
        .map(|(_, metres)| *metres)?;
    Some(one_step * step_factor(steps))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn factors_match_the_printed_multipliers_and_the_formula() {
        for (steps, printed) in [(1, 1.0), (2, 3.5), (3, 9.5), (4, 19.0), (5, 32.0)] {
            assert_eq!(step_factor(steps), printed);
            let n = f64::from(steps);
            assert!((1.75 * n * n - 2.75 * n + 2.0 - printed).abs() < 1e-12);
        }
    }

    #[test]
    fn printed_values_and_steps() {
        assert_eq!(vds_suction_reducer_length_m(150, 1), Some(11.0));
        assert_eq!(vds_suction_reducer_length_m(200, 2), Some(52.5));
        assert_eq!(vds_suction_reducer_length_m(40, 1), None);
        assert_eq!(reduction_steps(200, 150), Some(1));
        assert_eq!(reduction_steps(200, 125), Some(2));
        assert_eq!(reduction_steps(150, 200), None);
    }
}
