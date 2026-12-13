//! Gas properties and orifice gas flow for the delivery-time simulation.
//!
//! All quantities SI: pressure Pa (absolute unless named `_gauge`), temperature K,
//! area m², mass flow kg/s.

/// Litres per minute per m³/s.
const L_MIN_PER_M3_S: f64 = 60_000.0;
/// Pa per bar.
const PA_PER_BAR: f64 = 1.0e5;

/// Effective discharge area `A_e` of an orifice from its K-factor (l/min/bar^0.5).
///
/// The K-factor already contains the real head's discharge coefficient
/// (`Q = K·√p` is measured), so the effective area follows from Bernoulli
/// alone: `Q = A_e·√(2p/ρ)` ⇒ `A_e = K_SI·√(ρ/2)`, with `K_SI` in
/// m³/s/Pa^0.5. K 80 → 94.3 mm² (the research's `K/0.84` ≈ 95.2 mm² is the
/// same relation with a rounded constant). Decision D3 (plan §2): no further
/// coefficient.
pub fn effective_area_m2(k_l_min_bar: f64, water_density_kg_m3: f64) -> f64 {
    let k_si = k_l_min_bar / L_MIN_PER_M3_S / PA_PER_BAR.sqrt();
    k_si * (water_density_kg_m3 / 2.0).sqrt()
}

/// Water flow through an orifice of K-factor `k_si` (m³/s/Pa^0.5) at a
/// gauge pressure: `Q = K·√p`; 0 for `p ≤ 0`.
pub fn water_flow_m3_s(k_si: f64, p_gauge_pa: f64) -> f64 {
    if p_gauge_pa <= 0.0 {
        0.0
    } else {
        k_si * p_gauge_pa.sqrt()
    }
}

/// K-factor in SI (m³/s/Pa^0.5) from l/min/bar^0.5.
pub fn k_si(k_l_min_bar: f64) -> f64 {
    k_l_min_bar / L_MIN_PER_M3_S / PA_PER_BAR.sqrt()
}

/// Critical (choking) pressure ratio `p_amb/p = (2/(γ+1))^(γ/(γ−1))` (0.528 for γ = 1.4).
pub fn critical_ratio(gamma: f64) -> f64 {
    (2.0 / (gamma + 1.0)).powf(gamma / (gamma - 1.0))
}

/// Isentropic mass flow of gas from a vessel (stagnation pressure `p_abs`,
/// temperature `t_k`) through an effective area into the ambient `p_amb_abs`.
///
/// Choked for `p_amb/p ≤` [`critical_ratio`]:
/// `ṁ = A·p·√(γ/(R·T))·(2/(γ+1))^((γ+1)/(2(γ−1)))`;
/// subsonic above it:
/// `ṁ = A·p·√(2γ/((γ−1)·R·T)·(r^(2/γ) − r^((γ+1)/γ)))`, `r = p_amb/p`.
/// Both branches as integrated by Nam (2008), `MATH_CATALOGUE.md` Eq. N3 / CIB Eq. 22.
/// Zero when `p ≤ p_amb` (no back-flow of air into the pipe is modelled).
pub fn orifice_mass_flow_kg_s(
    p_abs: f64,
    t_k: f64,
    p_amb_abs: f64,
    area_m2: f64,
    gamma: f64,
    r_j_kg_k: f64,
) -> f64 {
    if p_abs.is_nan() || p_abs <= p_amb_abs || area_m2 <= 0.0 || t_k <= 0.0 {
        return 0.0;
    }
    let r = p_amb_abs / p_abs;
    if r <= critical_ratio(gamma) {
        let choke = (2.0 / (gamma + 1.0)).powf((gamma + 1.0) / (2.0 * (gamma - 1.0)));
        area_m2 * p_abs * (gamma / (r_j_kg_k * t_k)).sqrt() * choke
    } else {
        let bracket = r.powf(2.0 / gamma) - r.powf((gamma + 1.0) / gamma);
        area_m2 * p_abs * (2.0 * gamma / ((gamma - 1.0) * r_j_kg_k * t_k) * bracket.max(0.0)).sqrt()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn k80_effective_area_matches_the_research_convention() {
        let a = effective_area_m2(80.0, 1000.0) * 1e6;
        assert!((a - 94.28).abs() < 0.05, "{a}");
        // K/0.84 is the same relation with a rounded constant (about 1 % apart).
        assert!((a - 80.0 / 0.84).abs() / a < 0.015);
    }

    #[test]
    fn mass_flow_is_continuous_at_the_critical_ratio() {
        let gamma = 1.4;
        let p_amb = 101_325.0;
        let p_crit = p_amb / critical_ratio(gamma);
        let below = orifice_mass_flow_kg_s(p_crit * (1.0 - 1e-9), 293.0, p_amb, 1e-4, gamma, 287.0);
        let above = orifice_mass_flow_kg_s(p_crit * (1.0 + 1e-9), 293.0, p_amb, 1e-4, gamma, 287.0);
        assert!((below - above).abs() / above < 1e-6, "{below} vs {above}");
        assert_eq!(
            orifice_mass_flow_kg_s(p_amb, 293.0, p_amb, 1e-4, gamma, 287.0),
            0.0
        );
    }
}
