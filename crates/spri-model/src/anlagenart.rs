//! `Anlagenart` (system type) numbering of the calculation exchange files.
//!
//! The calculator stores the system type **0-based** (`Sprink.dat` line 27
//! field 1 minus one); the drawing/`DAT` field is 1-based.
//! [`valve_kind_from_anlagenart`]
//! is the single table behind the AEQUIVAL `Ventil` column
//! (`spri-calc/src/options.rs` delegates to it) and
//! [`system_type_slug_from_anlagenart`] is the same table for the plugin's
//! `SystemType` slug, so an imported `DAT` and a calculated project cannot
//! disagree about the system type.

use crate::network::ValveKind;

/// Calculator `Anlagenart` (0-based) for the 1-based `Anlagenart` field of a
/// `DAT` file (`Sprink.dat` line 27 field 1). The only place the file offset
/// is removed; the importer and the CLI both go through it.
pub fn anlagenart_from_dat_field(field: i32) -> i32 {
    field - 1
}

/// AEQUIVAL column of a `Ventil` counter for a calculator `Anlagenart`
/// (0-based).
///
/// `0/4 → N_` (wet, tandem), `1/2/3 → R_` (dry, dry+quick opener, pre-action),
/// `5 → P_` (deluge), `6 →` no column (hydrant) and `7 → P_` (the asymmetric
/// foam branch). Out-of-range values behave like the reader clamp
/// to wet.
pub fn valve_kind_from_anlagenart(anlagenart: i32) -> ValveKind {
    match anlagenart {
        0 | 4 => ValveKind::WetAlarm,
        1..=3 => ValveKind::DryAlarm,
        5 => ValveKind::Deluge,
        6 => ValveKind::NoColumn,
        7 => ValveKind::Deluge,
        _ => ValveKind::WetAlarm,
    }
}

/// Plugin `SystemType` serde slug (`kebab-case`) for a calculator
/// `Anlagenart` (0-based).
///
/// This is the same mapping as [`valve_kind_from_anlagenart`]: the eight
/// original types are `Nassanlage` (wet), `Trockenanlage` (dry),
/// `TrockenanlageMitSchnelloeffner` (dry + accelerator), `Vorgesteuerte
/// Trockenanlage` (pre-action), `Tandemanlage` (tail-end), `Sprühwasser-
/// löschanlage` (deluge), `Hydrantenanlage` (hydrant) and `Schaumlöschanlage`
/// (legacy foam type). A quick-opener dry system is `dry` plus the
/// `dry_accelerator` setting; [`anlagenart_has_quick_opener`] tells the
/// importer to set it.
pub fn system_type_slug_from_anlagenart(anlagenart: i32) -> &'static str {
    match anlagenart {
        0 => "wet",
        1 => "dry",
        // Trockenanlage mit Schnellöffner: same system type, accelerator flag.
        2 => "dry",
        3 => "pre-action",
        4 => "tail-end",
        5 => "deluge",
        6 => "hydrant",
        7 => "foam",
        _ => "wet",
    }
}

/// Whether the calculator `Anlagenart` (0-based) is the dry system with a
/// quick opener (`TrockenanlageMitSchnelloeffner`, index 2), which the plugin
/// models as `SystemType::Dry` plus `dry_accelerator`.
pub fn anlagenart_has_quick_opener(anlagenart: i32) -> bool {
    anlagenart == 2
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_valve_column_and_the_system_type_use_one_table() {
        // 0-based calculator indices.
        let rows = [
            (0, "wet", ValveKind::WetAlarm),
            (1, "dry", ValveKind::DryAlarm),
            (2, "dry", ValveKind::DryAlarm),
            (3, "pre-action", ValveKind::DryAlarm),
            (4, "tail-end", ValveKind::WetAlarm),
            (5, "deluge", ValveKind::Deluge),
            (6, "hydrant", ValveKind::NoColumn),
            (7, "foam", ValveKind::Deluge),
        ];
        for (anlagenart, slug, kind) in rows {
            assert_eq!(system_type_slug_from_anlagenart(anlagenart), slug);
            assert_eq!(valve_kind_from_anlagenart(anlagenart), kind);
        }
        assert!(anlagenart_has_quick_opener(2));
        assert!(!anlagenart_has_quick_opener(1));
        // Out-of-range values fall back to wet, like the reader clamp.
        assert_eq!(system_type_slug_from_anlagenart(99), "wet");
        assert_eq!(valve_kind_from_anlagenart(99), ValveKind::WetAlarm);
    }
}
