//! Display units: metric or US customary (Einheitensystem der Anzeige).
//!
//! The model and every stored value stay SI (Pa/bar, l/min, m, mm, m/s,
//! mm/min, m²). Conversion happens only at the UI boundary: dialogs (show and
//! parse), the dock panel, drawing labels, the results window and the report.
//! One place holds the exact conversion factors (NIST SP 811 / NIST Handbook
//! 44): inch, foot, US gallon and pound-force per square inch are all exact
//! definitions, so every conversion here round-trips.
//!
//! [`Units`] itself (the setting) lives in [`crate::setup::dialog`].

pub use crate::setup::dialog::Units;

/// Metres per foot (exact, NIST).
pub const M_PER_FT: f64 = 0.3048;
/// Millimetres per inch (exact, NIST).
pub const MM_PER_IN: f64 = 25.4;
/// Litres per US liquid gallon (exact, NIST: 231 in³).
pub const L_PER_GAL: f64 = 3.785_411_784;
/// Pascal per pound-force per square inch (NIST: 4.448 221 615 260 5 N / 0.000 645 16 m²).
pub const PA_PER_PSI: f64 = 6_894.757_293_168_361;
/// Pascal per bar (exact).
pub const PA_PER_BAR: f64 = 100_000.0;
/// Bar per psi.
pub const BAR_PER_PSI: f64 = PA_PER_PSI / PA_PER_BAR;
/// Square metres per square foot (exact).
pub const M2_PER_FT2: f64 = M_PER_FT * M_PER_FT;

/// Physical quantity shown in the UI (Größe).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Quantity {
    /// Pressure, SI bar (Druck).
    Pressure,
    /// Flow, SI l/min (Durchfluss).
    Flow,
    /// Length or elevation, SI m (Länge, Höhe).
    Length,
    /// Pipe diameter, SI mm (Durchmesser).
    Diameter,
    /// Velocity, SI m/s (Geschwindigkeit).
    Velocity,
    /// Application density, SI mm/min (Wasserbeaufschlagung).
    Density,
    /// Area, SI m² (Fläche).
    Area,
    /// Volume, SI m³ (Volumen); US display in gallons.
    Volume,
    /// Friction gradient, SI bar/m (Druckgefälle).
    PressureGradient,
    /// Small liquid volume, SI litres (Behältervolumen); US display in gallons.
    Litres,
}

impl Units {
    /// Display value per one SI unit of `quantity` (multiply SI by this).
    fn factor(self, quantity: Quantity) -> f64 {
        match self {
            Units::Metric => 1.0,
            Units::Us => match quantity {
                Quantity::Pressure => 1.0 / BAR_PER_PSI,
                Quantity::Flow => 1.0 / L_PER_GAL,
                Quantity::Length => 1.0 / M_PER_FT,
                Quantity::Diameter => 1.0 / MM_PER_IN,
                Quantity::Velocity => 1.0 / M_PER_FT,
                // mm/min = l/(min·m²); gpm/ft² = (l/min / L_PER_GAL) / (m² / M2_PER_FT2)
                Quantity::Density => M2_PER_FT2 / L_PER_GAL,
                Quantity::Area => 1.0 / M2_PER_FT2,
                // m³ → gal: 1000 l per m³.
                Quantity::Volume => 1000.0 / L_PER_GAL,
                // bar/m → psi/ft: (1/BAR_PER_PSI) psi per (1/M_PER_FT) ft.
                Quantity::PressureGradient => M_PER_FT / BAR_PER_PSI,
                Quantity::Litres => 1.0 / L_PER_GAL,
            },
        }
    }

    /// Unit symbol of `quantity` in this system.
    pub fn unit(self, quantity: Quantity) -> &'static str {
        match (self, quantity) {
            (Units::Metric, Quantity::Pressure) => "bar",
            (Units::Us, Quantity::Pressure) => "psi",
            (Units::Metric, Quantity::Flow) => "l/min",
            (Units::Us, Quantity::Flow) => "gpm",
            (Units::Metric, Quantity::Length) => "m",
            (Units::Us, Quantity::Length) => "ft",
            (Units::Metric, Quantity::Diameter) => "mm",
            (Units::Us, Quantity::Diameter) => "in",
            (Units::Metric, Quantity::Velocity) => "m/s",
            (Units::Us, Quantity::Velocity) => "ft/s",
            (Units::Metric, Quantity::Density) => "mm/min",
            (Units::Us, Quantity::Density) => "gpm/ft²",
            (Units::Metric, Quantity::Area) => "m²",
            (Units::Us, Quantity::Area) => "ft²",
            (Units::Metric, Quantity::Volume) => "m³",
            (Units::Us, Quantity::Volume) => "gal",
            (Units::Metric, Quantity::Litres) => "l",
            (Units::Us, Quantity::Litres) => "gal",
            (Units::Metric, Quantity::PressureGradient) => "bar/m",
            (Units::Us, Quantity::PressureGradient) => "psi/ft",
        }
    }

    /// K-factor unit symbol (`Q = K·p^n`).
    pub fn k_factor_unit(self) -> &'static str {
        match self {
            Units::Metric => "l/min·bar^-n",
            Units::Us => "gpm·psi^-n",
        }
    }

    /// SI value → display value.
    pub fn to_display(self, quantity: Quantity, si: f64) -> f64 {
        si * self.factor(quantity)
    }

    /// Display value (as typed by the user) → SI value.
    pub fn from_display(self, quantity: Quantity, display: f64) -> f64 {
        display / self.factor(quantity)
    }

    /// [`Units::to_display`] of an optional SI bound.
    pub fn to_display_opt(self, quantity: Quantity, si: Option<f64>) -> Option<f64> {
        si.map(|value| self.to_display(quantity, value))
    }

    /// Display value with `decimals` digits and the unit, e.g. `"2.50 bar"`.
    ///
    /// The number itself goes through [`format_number_in`], the one print
    /// formatter of report HTML, PDF, XLSX/CSV and the results window
    /// (German decimal comma, no thousands separator).
    pub fn format(self, quantity: Quantity, si: f64, decimals: usize) -> String {
        format!(
            "{} {}",
            format_number(self.to_display(quantity, si), decimals),
            self.unit(quantity)
        )
    }

    /// Display value with `decimals` digits, no unit.
    pub fn format_value(self, quantity: Quantity, si: f64, decimals: usize) -> String {
        format_number(self.to_display(quantity, si), decimals)
    }

    /// An already display-unit value with `decimals` digits and no unit
    /// (K-factors, counts and other values without a [`Quantity`]).
    pub fn format_display(self, value: f64, decimals: usize) -> String {
        format_number(value, decimals)
    }

    /// Display value with at most `decimals` digits and no trailing zeros
    /// (`2.0` → `"2"`, `6.5617` → `"6.6"` for one digit), no unit.
    pub fn format_compact(self, quantity: Quantity, si: f64, decimals: usize) -> String {
        let text = format_number(self.to_display(quantity, si), decimals);
        let separator = decimal_separator(&crate::i18n::language());
        if text.contains(separator) {
            text.trim_end_matches('0')
                .trim_end_matches(separator)
                .to_string()
        } else {
            text
        }
    }

    /// K-factor SI (`l/min·bar^-n`) → display, exponent `n` of the sprinkler.
    pub fn k_factor_to_display(self, exponent_n: f64, k_si: f64) -> f64 {
        match self {
            Units::Metric => k_si,
            Units::Us => k_si / k_factor_si_per_us(exponent_n),
        }
    }

    /// K-factor display → SI (`l/min·bar^-n`), exponent `n` of the sprinkler.
    pub fn k_factor_from_display(self, exponent_n: f64, k_display: f64) -> f64 {
        match self {
            Units::Metric => k_display,
            Units::Us => k_display * k_factor_si_per_us(exponent_n),
        }
    }

    /// Display precision matching the metric precision of `decimals`: US
    /// values keep the same number of digits (psi and gpm carry a similar
    /// resolution to bar and l/min at fire-protection magnitudes).
    pub fn decimals(self, quantity: Quantity, metric_decimals: usize) -> usize {
        match (self, quantity) {
            (Units::Us, Quantity::Pressure) => metric_decimals.saturating_sub(1),
            _ => metric_decimals,
        }
    }
}

/// Decimal separator of a print language: comma for German, otherwise dot
/// (no thousands separator in any language).
pub fn decimal_separator(language: &str) -> char {
    if language.trim().eq_ignore_ascii_case("de") {
        ','
    } else {
        '.'
    }
}

/// Format `value` in an explicit language with `decimals` digits, no
/// thousands separator, and the language's decimal separator.
///
/// This is the **single** number formatter of every printed output; renderers
/// must not format numbers themselves.
pub fn format_number_in(language: &str, value: f64, decimals: usize) -> String {
    let text = format!("{value:.decimals$}");
    let separator = decimal_separator(language);
    if separator == '.' {
        text
    } else {
        text.replace('.', ",")
    }
}

/// Parse a number the user typed into a text or table cell: either decimal
/// separator (`1,5` or `1.5`), surrounding blanks ignored. The counterpart of
/// [`format_number`], which writes a comma in German, so every user-typed
/// text number must be read through this (machine payloads/stamps use `.`).
pub fn parse_number(text: &str) -> Option<f64> {
    text.trim().replace(',', ".").parse::<f64>().ok()
}

/// [`format_number_in`] in the active language.
pub fn format_number(value: f64, decimals: usize) -> String {
    format_number_in(&crate::i18n::language(), value, decimals)
}

/// Catalog message `key` whose `{unit}` placeholder is the unit symbol of
/// `quantity` (used for dialog labels such as `"Design area ({unit}):"`).
pub fn unit_label(key: &'static str, units: Units, quantity: Quantity) -> String {
    crate::i18n::tf(key, &[("unit", &units.unit(quantity))])
}

/// A numeric dialog control shown in `units`: the SI default and minimum are
/// converted for display; the typed value is converted back with
/// [`crate::dialog_values::number_si`] using the same `units` and `quantity`.
pub fn number_control(
    units: Units,
    quantity: Quantity,
    id: &str,
    label: String,
    default_si: f64,
    min_si: Option<f64>,
) -> ocs_plugin_api::dialog::DialogControl {
    ocs_plugin_api::dialog::DialogControl::Number {
        id: id.to_string(),
        label,
        default: units.to_display(quantity, default_si),
        min: min_si.map(|min| units.to_display(quantity, min)),
        max: None,
        step: None,
    }
}

/// The units of the active session (project settings), metric until a
/// project is loaded.
pub fn current() -> Units {
    crate::setup::current_state().1.units
}

/// Unit symbol of `quantity` in the units of the active session, for
/// validation texts that name a limit (`"must be ≥ 0 psi"`).
pub fn current_unit(quantity: Quantity) -> &'static str {
    current().unit(quantity)
}

/// SI `value` of `quantity` in the active display units with its unit and
/// at most 3 decimals (`"6.9 psi"`), for validation texts that quote a value.
pub fn shown(quantity: Quantity, si: f64) -> String {
    shown_in(current(), quantity, si)
}

/// [`shown`] with explicit display `units`.
pub fn shown_in(units: Units, quantity: Quantity, si: f64) -> String {
    format!(
        "{} {}",
        units.format_compact(quantity, si, 3),
        units.unit(quantity)
    )
}

/// `K_SI / K_US` for exponent `n`: `Q_gpm = K_US·p_psi^n` and
/// `Q_lpm = K_SI·p_bar^n` give `K_SI/K_US = L_PER_GAL / BAR_PER_PSI^n`.
/// For `n = 0.5` this is 14.417 (the customary rounded value is 14.4).
pub fn k_factor_si_per_us(exponent_n: f64) -> f64 {
    L_PER_GAL / BAR_PER_PSI.powf(exponent_n)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [Quantity; 10] = [
        Quantity::Pressure,
        Quantity::Flow,
        Quantity::Length,
        Quantity::Diameter,
        Quantity::Velocity,
        Quantity::Density,
        Quantity::Area,
        Quantity::Volume,
        Quantity::PressureGradient,
        Quantity::Litres,
    ];

    #[test]
    fn every_quantity_round_trips_in_both_systems() {
        for units in Units::ALL {
            for quantity in ALL {
                for si in [0.0, 0.013, 1.0, 12.5, 4_321.0] {
                    let back = units.from_display(quantity, units.to_display(quantity, si));
                    assert!(
                        (back - si).abs() <= 1e-12 * si.abs().max(1.0),
                        "{units:?} {quantity:?} {si} -> {back}"
                    );
                }
            }
        }
    }

    #[test]
    fn metric_is_the_identity() {
        for quantity in ALL {
            assert_eq!(Units::Metric.to_display(quantity, 7.25), 7.25);
        }
    }

    #[test]
    fn known_us_values() {
        // 10 bar = 145.038 psi; 1000 l/min = 264.172 gpm; 3.048 m = 10 ft.
        assert!((Units::Us.to_display(Quantity::Pressure, 10.0) - 145.0377).abs() < 1e-3);
        assert!((Units::Us.to_display(Quantity::Flow, 1000.0) - 264.1721).abs() < 1e-3);
        assert!((Units::Us.to_display(Quantity::Length, 3.048) - 10.0).abs() < 1e-12);
        assert!((Units::Us.to_display(Quantity::Diameter, 50.8) - 2.0).abs() < 1e-12);
        assert!((Units::Us.to_display(Quantity::Velocity, 3.048) - 10.0).abs() < 1e-12);
        // 1 gpm/ft² = 40.7458 mm/min (NFPA 13 density conversion).
        assert!((Units::Us.from_display(Quantity::Density, 1.0) - 40.7458).abs() < 1e-3);
        // 10 ft² = 0.9290304 m².
        assert!((Units::Us.from_display(Quantity::Area, 10.0) - 0.929_030_4).abs() < 1e-9);
        // 0.01 bar/m = 0.0442 psi/ft.
        assert!((Units::Us.to_display(Quantity::PressureGradient, 0.01) - 0.044_207).abs() < 1e-5);
        // 1000 l = 264.172 gal.
        assert!((Units::Us.to_display(Quantity::Volume, 1.0) - 264.1721).abs() < 1e-3);
    }

    #[test]
    fn k_factor_80_metric_is_about_5_6_us() {
        let us = Units::Us.k_factor_to_display(0.5, 80.0);
        // Exact factor 14.417: 5.549; the customary rounded 14.4 gives 5.556.
        assert!((us - 5.549).abs() < 1e-3, "{us}");
        assert!((k_factor_si_per_us(0.5) - 14.417).abs() < 1e-3);
    }

    #[test]
    fn k_factor_round_trips_for_every_exponent() {
        for n in [0.4, 0.5, 0.6, 1.0] {
            let k = Units::Us.k_factor_from_display(n, Units::Us.k_factor_to_display(n, 115.0));
            assert!((k - 115.0).abs() < 1e-9);
        }
    }

    #[test]
    fn k_factor_conversion_reproduces_the_flow() {
        // Same physical sprinkler: metric 80 at 1.5 bar, US at the same pressure in psi.
        let n = 0.5;
        let q_lpm = 80.0 * 1.5_f64.powf(n);
        let k_us = Units::Us.k_factor_to_display(n, 80.0);
        let q_gpm = k_us * (1.5 / BAR_PER_PSI).powf(n);
        assert!((q_gpm * L_PER_GAL - q_lpm).abs() < 1e-9);
    }

    #[test]
    fn compact_format_trims_zeros() {
        assert_eq!(
            Units::Metric.format_compact(Quantity::Velocity, 2.0, 1),
            "2"
        );
        assert_eq!(Units::Us.format_compact(Quantity::Velocity, 3.048, 1), "10");
        assert_eq!(Units::Us.format_compact(Quantity::Velocity, 2.0, 1), "6.6");
    }

    #[test]
    fn format_adds_the_unit() {
        assert_eq!(Units::Metric.format(Quantity::Pressure, 2.5, 2), "2.50 bar");
        assert_eq!(Units::Us.format(Quantity::Length, 3.048, 1), "10.0 ft");
    }
}
