//! Water-supply characterization for `SPRI_SUPPLY` and `SPRI_EDIT`.
//!
//! The dialog offers three supply types:
//!
//! * fixed pressure at the connection point,
//! * a water-main / flow test (`ps` static, `pr` residual at `Qr`), and
//! * a catalog pump or a manually entered pump curve plus suction pressure.
//!
//! All values in the dialog/stamp are display units: pressure **bar**, flow
//! **l/min**, elevation **m**. [`spri_model::SupplyKind`] conversion happens at
//! the calculation boundary. The stamp keeps the parameters in its `extra`
//! map, which keeps old `skind`/`p` stamps readable (the parser treats unknown
//! keys as preserved extras, and [`SupplyParams::from_stamp`] falls back to
//! `p` for old fixed-pressure records).

use crate::i18n::{t, tf};
use crate::units::{unit_label, Quantity};
use std::collections::BTreeMap;
use std::path::PathBuf;

use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogValue};
use spri_catalog::pumps::{pump_file, PumpCatalog};
use spri_hydraulics::pump::PumpCurve;
use spri_model::{Flow, Length, Pressure, SupplyKind, SupplyPoint, HEAD_BAR_PER_M};

use crate::dialog_values::{choice_index, number_si};
use crate::persist::{SupplyKindToken, SupplyStamp};

/// Number of points in a generated water-main test curve.
pub const MAIN_TEST_CURVE_POINTS: usize = 13;

/// Largest flow fraction of a generated water-main test curve (`1.5·Qr`).
const MAIN_TEST_MAX_FRACTION: f64 = 1.5;

/// Pump selection from the catalog.
#[derive(Debug, Clone, PartialEq)]
pub struct PumpChoice {
    /// Catalog id (`PUMPKENN.dat` `ID`).
    pub id: String,
    /// Human name (`Name_0`).
    pub name: String,
    /// Catalog group / manufacturer label (`[GROUPS] G_%02i`).
    pub group: String,
    /// Curve points `(Q l/min, H bar)`, ascending in Q.
    pub points_lpm_bar: Vec<(f64, f64)>,
}

impl PumpChoice {
    /// Choice label shown in the dialog.
    pub fn label(&self) -> String {
        if self.name.trim().is_empty() {
            tf("supply.pump", &[("id", &self.id)])
        } else if self.id.trim().is_empty() {
            self.name.clone()
        } else {
            tf("supply.pump_2", &[("id", &self.id), ("name", &self.name)])
        }
    }
}

/// The supply parameters edited by the dialog and persisted in `SPRI_SUPPLY`.
#[derive(Debug, Clone, PartialEq)]
pub enum SupplyParams {
    /// Fixed pressure at the connection point (Einspeisedruck), bar.
    Fixed {
        /// Pressure in bar.
        pressure_bar: f64,
    },
    /// Tank supply (Behälter): static head of the water level above the node.
    Tank {
        /// Water level above the connection node in metres.
        level_m: f64,
    },
    /// Water main / flow test (Wasserhaupt / Durchflussmessung).
    MainTest {
        /// Static pressure `ps` in bar.
        static_bar: f64,
        /// Residual pressure `pr` at the test flow, bar.
        residual_bar: f64,
        /// Test flow `Qr` in l/min.
        test_flow_lpm: f64,
        /// Test point elevation relative to the connection in m (positive =
        /// test point above the connection; the static head is subtracted).
        elevation_m: f64,
    },
    /// Pump curve shifted by the suction-side pressure.
    Pump {
        /// Catalog id, empty for a manually entered curve.
        pump_id: String,
        /// Catalog name, empty for a manual curve.
        pump_name: String,
        /// Effective suction pressure in bar (tank level × 0.0981 included).
        suction_bar: f64,
        /// Tank water level above the pump in m, when the suction was entered
        /// as a level rather than a pressure.
        tank_level_m: Option<f64>,
        /// Pump curve points in `(Q l/min, H bar)` before/after the shift; the
        /// stored points already include the suction pressure.
        curve_lpm_bar: Vec<(f64, f64)>,
    },
}

impl Default for SupplyParams {
    fn default() -> Self {
        Self::Fixed { pressure_bar: 4.0 }
    }
}

/// Validation error of a submitted supply dialog.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum SupplyError {
    /// A number is missing or not finite.
    #[error("{}", crate::i18n::tf("supply.must_be_a_finite_number", &[("v0", &.0)]))]
    NotFinite(&'static str),
    /// Fixed pressure is negative.
    #[error("{}", crate::i18n::tf("supply.fixed_pressure_must_be_0", &[("unit", &crate::units::current_unit(crate::units::Quantity::Pressure))]))]
    NegativePressure,
    /// Tank level must be finite and non-negative.
    #[error("{}", crate::i18n::tf("supply.tank_level_must_be_finite", &[("unit", &crate::units::current_unit(crate::units::Quantity::Length))]))]
    TankLevel,
    /// `ps > pr > 0` is required.
    #[error("{}", crate::i18n::tf("supply.static_pressure_ps_must_be", &[("unit", &crate::units::current_unit(crate::units::Quantity::Pressure))]))]
    MainPressureOrder,
    /// `Qr > 0` is required.
    #[error("{}", crate::i18n::tf("supply.test_flow_qr_must_be", &[("unit", &crate::units::current_unit(crate::units::Quantity::Flow))]))]
    MainFlow,
    /// A manual pump curve needs 3–6 points.
    #[error("{}", crate::i18n::tf("supply.enter_3_to_6_pump", &[]))]
    PumpPointCount,
    /// Pump curve flows must be non-negative and strictly increasing.
    #[error("{}", crate::i18n::tf("supply.pump_curve_flows_must_be", &[]))]
    PumpFlowOrder,
    /// The selected catalog pump has no usable curve.
    #[error("{}", crate::i18n::tf("supply.the_selected_catalog_pump_has", &[]))]
    EmptyPumpCurve,
}

impl SupplyParams {
    /// Stamp kind token for this supply.
    pub fn kind_token(&self) -> SupplyKindToken {
        match self {
            SupplyParams::Fixed { .. } => SupplyKindToken::Fixed,
            SupplyParams::Tank { .. } => SupplyKindToken::Tank,
            SupplyParams::MainTest { .. } | SupplyParams::Pump { .. } => SupplyKindToken::Curve,
        }
    }

    /// Label stored in the model's `Supply::label` (the panel/report name).
    pub fn label(&self) -> String {
        let units = crate::units::current();
        match self {
            SupplyParams::Fixed { pressure_bar } => tf(
                "supply.fixed_pressure_bar",
                &[(
                    "pressure_bar",
                    &units.format(Quantity::Pressure, *pressure_bar, 2),
                )],
            ),
            SupplyParams::Tank { level_m } => tf(
                "supply.tank_level_m_bar",
                &[
                    ("level_m", &units.format(Quantity::Length, *level_m, 2)),
                    (
                        "WATER_HEAD_BAR_PER_M",
                        &format!("{:.3}", level_m * HEAD_BAR_PER_M),
                    ),
                ],
            ),
            SupplyParams::MainTest {
                static_bar,
                residual_bar,
                test_flow_lpm,
                elevation_m,
            } => tf(
                "supply.water_main_test_bar_at",
                &[
                    (
                        "static_bar",
                        &units.format(Quantity::Pressure, *static_bar, 2),
                    ),
                    (
                        "residual_bar",
                        &units.format(Quantity::Pressure, *residual_bar, 2),
                    ),
                    (
                        "test_flow_lpm",
                        &units.format(Quantity::Flow, *test_flow_lpm, 1),
                    ),
                    (
                        "elevation_m",
                        &units.format(Quantity::Length, *elevation_m, 2),
                    ),
                ],
            ),
            SupplyParams::Pump {
                pump_id,
                pump_name,
                suction_bar,
                tank_level_m,
                ..
            } => {
                let device = if !pump_name.trim().is_empty() {
                    pump_name.clone()
                } else if !pump_id.trim().is_empty() {
                    tf("supply.id", &[("pump_id", &pump_id)])
                } else {
                    t("supply.manual_curve").to_string()
                };
                let suction = match tank_level_m {
                    Some(level) => tf(
                        "supply.tank_level_m_bar_2",
                        &[
                            ("level", &format!("{:.2}", level)),
                            (
                                "suction_bar",
                                &units.format(Quantity::Pressure, *suction_bar, 3),
                            ),
                        ],
                    ),
                    None => tf(
                        "supply.suction_bar",
                        &[(
                            "suction_bar",
                            &units.format(Quantity::Pressure, *suction_bar, 3),
                        )],
                    ),
                };
                tf(
                    "supply.pump_3",
                    &[("device", &device), ("suction", &suction)],
                )
            }
        }
    }

    /// Curve points `(Q l/min, p bar)` used by the solver, if this is a curve
    /// supply.
    pub fn curve_lpm_bar(&self) -> Option<Vec<(f64, f64)>> {
        match self {
            SupplyParams::Fixed { .. } | SupplyParams::Tank { .. } => None,
            SupplyParams::MainTest { .. } => {
                let SupplyParams::MainTest {
                    static_bar,
                    residual_bar,
                    test_flow_lpm,
                    elevation_m,
                } = *self
                else {
                    return None;
                };
                Some(main_test_curve(
                    static_bar,
                    residual_bar,
                    test_flow_lpm,
                    elevation_m,
                ))
            }
            SupplyParams::Pump { curve_lpm_bar, .. } => Some(curve_lpm_bar.clone()),
        }
    }

    /// Check the values against the rules the supply dialog enforces.
    ///
    /// This is the single validation rule for a supply: the dialog
    /// ([`supply_params_from_values`]) and the internal
    /// `SPRI_SUPPLY_APPLY` decoder both call it, so a scripted command cannot
    /// store a value the dialog would reject.
    pub fn validate(&self) -> Result<(), SupplyError> {
        match self {
            SupplyParams::Fixed { pressure_bar } => {
                if !pressure_bar.is_finite() {
                    return Err(SupplyError::NotFinite(t("supply.fixed_pressure_2")));
                }
                if *pressure_bar < 0.0 {
                    return Err(SupplyError::NegativePressure);
                }
            }
            SupplyParams::Tank { level_m } => {
                if !level_m.is_finite() {
                    return Err(SupplyError::NotFinite(t("supply.tank_level")));
                }
                if *level_m < 0.0 {
                    return Err(SupplyError::TankLevel);
                }
            }
            SupplyParams::MainTest {
                static_bar,
                residual_bar,
                test_flow_lpm,
                elevation_m,
            } => {
                if !static_bar.is_finite() {
                    return Err(SupplyError::NotFinite(t("supply.static_pressure_ps")));
                }
                if !residual_bar.is_finite() {
                    return Err(SupplyError::NotFinite(t("supply.residual_pressure_pr")));
                }
                if !test_flow_lpm.is_finite() {
                    return Err(SupplyError::NotFinite(t("supply.test_flow_qr")));
                }
                if !elevation_m.is_finite() {
                    return Err(SupplyError::NotFinite(t("supply.elevation_z")));
                }
                if !(*static_bar > *residual_bar && *residual_bar > 0.0) {
                    return Err(SupplyError::MainPressureOrder);
                }
                if *test_flow_lpm <= 0.0 {
                    return Err(SupplyError::MainFlow);
                }
            }
            SupplyParams::Pump {
                pump_id,
                suction_bar,
                tank_level_m,
                curve_lpm_bar,
                ..
            } => {
                if let Some(level) = tank_level_m {
                    if !level.is_finite() {
                        return Err(SupplyError::NotFinite(t("supply.tank_level")));
                    }
                    if *level < 0.0 {
                        return Err(SupplyError::TankLevel);
                    }
                }
                if !suction_bar.is_finite() {
                    return Err(SupplyError::NotFinite(t("supply.suction_pressure")));
                }
                validate_curve_points(curve_lpm_bar)?;
                // A manual curve is entered in the dialog's 3–6 row table;
                // catalog curves come from the pump file and only need two
                // usable points plus finite, increasing flows.
                if pump_id.is_empty() {
                    if !(3..=6).contains(&curve_lpm_bar.len()) {
                        return Err(SupplyError::PumpPointCount);
                    }
                } else if curve_lpm_bar.len() < 2 {
                    return Err(SupplyError::EmptyPumpCurve);
                }
            }
        }
        Ok(())
    }

    /// Persistable extra fields for the entity stamp (bar, l/min, m).
    pub fn to_extra(&self) -> BTreeMap<String, String> {
        let mut extra = BTreeMap::new();
        extra.insert("slabel".to_string(), truncate(&self.label(), 180));
        match self {
            SupplyParams::Fixed { pressure_bar } => {
                extra.insert("smode".to_string(), "fixed".to_string());
                extra.insert("p".to_string(), format!("{pressure_bar:.6}"));
            }
            SupplyParams::Tank { level_m } => {
                extra.insert("smode".to_string(), "tank".to_string());
                extra.insert("level".to_string(), format!("{level_m:.6}"));
            }
            SupplyParams::MainTest {
                static_bar,
                residual_bar,
                test_flow_lpm,
                elevation_m,
            } => {
                extra.insert("smode".to_string(), "main".to_string());
                extra.insert("ps".to_string(), format!("{static_bar:.6}"));
                extra.insert("pr".to_string(), format!("{residual_bar:.6}"));
                extra.insert("qr".to_string(), format!("{test_flow_lpm:.6}"));
                extra.insert("dz".to_string(), format!("{elevation_m:.6}"));
                if let Some(points) = self.curve_lpm_bar() {
                    write_curve(&mut extra, &points);
                }
            }
            SupplyParams::Pump {
                pump_id,
                pump_name,
                suction_bar,
                tank_level_m,
                curve_lpm_bar,
            } => {
                extra.insert("smode".to_string(), "pump".to_string());
                extra.insert("pump".to_string(), truncate(pump_id, 80));
                extra.insert("pname".to_string(), truncate(pump_name, 120));
                extra.insert("suction".to_string(), format!("{suction_bar:.6}"));
                if let Some(level) = tank_level_m {
                    extra.insert("level".to_string(), format!("{level:.6}"));
                }
                write_curve(&mut extra, curve_lpm_bar);
            }
        }
        extra
    }

    /// Read the parameters from a supply stamp.
    ///
    /// Old stamps (before this task) only carry `skind` and, for fixed
    /// pressure, `p`; those still load. A curve stamp without the new keys is
    /// reported as `None` so the caller can keep the project record fallback.
    pub fn from_stamp(stamp: &SupplyStamp) -> Option<Self> {
        match stamp.kind? {
            SupplyKindToken::Fixed => {
                // A missing `p` is an old/incomplete stamp: leave the value to
                // the project model instead of inventing 0 bar (the gather step
                // has a stored-supply fallback; the design record defaults to
                // 4 bar when it has to fill the row).
                let pressure = stamp
                    .extra
                    .get("p")
                    .and_then(|value| value.parse::<f64>().ok())
                    .filter(|value| value.is_finite())?;
                Some(SupplyParams::Fixed {
                    pressure_bar: pressure,
                })
            }
            SupplyKindToken::Tank => {
                let level_m = number_extra(stamp, "level")
                    .or_else(|| number_extra(stamp, "level_m"))
                    .unwrap_or(0.0);
                Some(SupplyParams::Tank { level_m })
            }
            SupplyKindToken::Curve => {
                let mode = stamp.extra.get("smode").map(String::as_str)?;
                match mode {
                    "fixed" => {
                        let pressure = number_extra(stamp, "p").unwrap_or(0.0);
                        Some(SupplyParams::Fixed {
                            pressure_bar: pressure,
                        })
                    }
                    "main" => {
                        let static_bar = number_extra(stamp, "ps")?;
                        let residual_bar = number_extra(stamp, "pr")?;
                        let test_flow_lpm = number_extra(stamp, "qr")?;
                        let elevation_m = number_extra(stamp, "dz").unwrap_or(0.0);
                        Some(SupplyParams::MainTest {
                            static_bar,
                            residual_bar,
                            test_flow_lpm,
                            elevation_m,
                        })
                    }
                    "pump" => {
                        let curve_lpm_bar = read_curve(&stamp.extra)?;
                        Some(SupplyParams::Pump {
                            pump_id: stamp.extra.get("pump").cloned().unwrap_or_default(),
                            pump_name: stamp.extra.get("pname").cloned().unwrap_or_default(),
                            suction_bar: number_extra(stamp, "suction").unwrap_or(0.0),
                            tank_level_m: number_extra(stamp, "level"),
                            curve_lpm_bar,
                        })
                    }
                    _ => None,
                }
            }
        }
    }

    /// Build the model supply kind (SI: m³/s, Pa).
    pub fn to_supply_kind(&self) -> SupplyKind {
        match self {
            SupplyParams::Fixed { pressure_bar } => {
                SupplyKind::FixedPressure(Pressure::from_bar(*pressure_bar))
            }
            SupplyParams::Tank { level_m } => SupplyKind::Tank {
                level_m: Length::from_m(*level_m),
            },
            _ => SupplyKind::Curve(
                self.curve_lpm_bar()
                    .unwrap_or_default()
                    .into_iter()
                    .map(|(flow_lpm, pressure_bar)| SupplyPoint {
                        flow: Flow::from_l_min(flow_lpm),
                        pressure: Pressure::from_bar(pressure_bar),
                    })
                    .collect(),
            ),
        }
    }

    /// Dialog choice index (fixed = 0, main test = 1, pump = 2, tank = 3).
    pub fn kind_index(&self) -> usize {
        match self {
            SupplyParams::Fixed { .. } => 0,
            SupplyParams::MainTest { .. } => 1,
            SupplyParams::Pump { .. } => 2,
            SupplyParams::Tank { .. } => 3,
        }
    }

    /// Parameters for a freshly chosen dialog kind, carrying over the values
    /// of the same kind when `current` already is that kind.
    ///
    /// The supply dialog is split into a kind choice and one kind-specific
    /// step (the host's modal dialogs do not scroll, so showing every field at
    /// once gets cut off). Switching the kind re-opens the dialog with this
    /// value set.
    pub fn for_kind(kind: usize, current: &SupplyParams) -> Self {
        match kind {
            0 => match current {
                SupplyParams::Fixed { pressure_bar } => SupplyParams::Fixed {
                    pressure_bar: *pressure_bar,
                },
                _ => SupplyParams::Fixed { pressure_bar: 4.0 },
            },
            1 => match current {
                SupplyParams::MainTest { .. } => current.clone(),
                _ => SupplyParams::MainTest {
                    static_bar: 6.0,
                    residual_bar: 4.0,
                    test_flow_lpm: 1000.0,
                    elevation_m: 0.0,
                },
            },
            2 => match current {
                SupplyParams::Pump { .. } => current.clone(),
                _ => SupplyParams::Pump {
                    pump_id: String::new(),
                    pump_name: String::new(),
                    suction_bar: 0.0,
                    tank_level_m: None,
                    curve_lpm_bar: default_manual_curve(),
                },
            },
            _ => match current {
                SupplyParams::Tank { level_m } => SupplyParams::Tank { level_m: *level_m },
                _ => SupplyParams::Tank { level_m: 0.0 },
            },
        }
    }
}

fn number_extra(stamp: &SupplyStamp, key: &str) -> Option<f64> {
    stamp
        .extra
        .get(key)
        .and_then(|value| value.parse::<f64>().ok())
        .filter(|value| value.is_finite())
}

pub(crate) fn write_curve(extra: &mut BTreeMap<String, String>, points: &[(f64, f64)]) {
    let flows = points
        .iter()
        .map(|(flow, _)| format!("{flow:.6}"))
        .collect::<Vec<_>>()
        .join(",");
    let pressures = points
        .iter()
        .map(|(_, pressure)| format!("{pressure:.6}"))
        .collect::<Vec<_>>()
        .join(",");
    extra.insert("cq".to_string(), flows);
    extra.insert("cp".to_string(), pressures);
}

pub(crate) fn read_curve(extra: &BTreeMap<String, String>) -> Option<Vec<(f64, f64)>> {
    let flows = extra.get("cq")?;
    let pressures = extra.get("cp")?;
    let flows = parse_list(flows)?;
    let pressures = parse_list(pressures)?;
    if flows.len() != pressures.len() || flows.len() < 2 {
        return None;
    }
    Some(flows.into_iter().zip(pressures).collect())
}

fn parse_list(text: &str) -> Option<Vec<f64>> {
    let mut values = Vec::new();
    for token in text.split(',') {
        if token.trim().is_empty() {
            continue;
        }
        let value = token.trim().parse::<f64>().ok()?;
        if !value.is_finite() {
            return None;
        }
        values.push(value);
    }
    Some(values)
}

/// Generate the standard water-main test curve:
/// `p(Q) = ps − (ps − pr)·(Q/Qr)^1.85`, minus `0.0981·Δz` bar.
///
/// The curve has [`MAIN_TEST_CURVE_POINTS`] evenly spaced points from `Q = 0`
/// to `1.5·Qr` (including `Qr`, so `p(Qr) = pr − 0.0981·Δz`).
pub fn main_test_curve(
    static_bar: f64,
    residual_bar: f64,
    test_flow_lpm: f64,
    elevation_m: f64,
) -> Vec<(f64, f64)> {
    let static_head_bar = HEAD_BAR_PER_M * elevation_m;
    (0..MAIN_TEST_CURVE_POINTS)
        .map(|index| {
            let fraction =
                MAIN_TEST_MAX_FRACTION * index as f64 / (MAIN_TEST_CURVE_POINTS - 1) as f64;
            let flow = test_flow_lpm * fraction;
            let pressure =
                static_bar - (static_bar - residual_bar) * fraction.powf(1.85) - static_head_bar;
            (flow, pressure)
        })
        .collect()
}

/// Shift every pump-curve pressure by `suction_bar`.
pub fn shift_curve(points: &[(f64, f64)], suction_bar: f64) -> Vec<(f64, f64)> {
    points
        .iter()
        .map(|(flow, pressure)| (*flow, pressure + suction_bar))
        .collect()
}

/// Available pressure of a stored curve at `flow_lpm`, using the solver's
/// monotone Hermite interpolation (`spri-hydraulics::pump::PumpCurve`).
pub fn curve_pressure_bar(points_lpm_bar: &[(f64, f64)], flow_lpm: f64) -> Option<f64> {
    PumpCurve::new(points_lpm_bar.to_vec())
        .ok()
        .map(|curve| curve.head_bar(flow_lpm))
}

// ---------------------------------------------------------------------------
// Stamp conversion for the calc gatherer
// ---------------------------------------------------------------------------

/// Model [`SupplyKind`] described by a stamp, if it carries enough data.
pub fn supply_kind_from_stamp(stamp: &SupplyStamp) -> Option<SupplyKind> {
    match stamp.kind? {
        SupplyKindToken::Fixed => {
            let pressure = stamp
                .extra
                .get("p")
                .and_then(|value| value.parse::<f64>().ok())
                .filter(|value| value.is_finite())?;
            Some(SupplyKind::FixedPressure(Pressure::from_bar(pressure)))
        }
        SupplyKindToken::Tank => {
            let level = stamp
                .extra
                .get("level")
                .or_else(|| stamp.extra.get("level_m"))
                .and_then(|value| value.parse::<f64>().ok())
                .filter(|value| value.is_finite())
                .unwrap_or(0.0);
            Some(SupplyKind::Tank {
                level_m: Length::from_m(level),
            })
        }
        SupplyKindToken::Curve => Some(SupplyParams::from_stamp(stamp)?.to_supply_kind()),
    }
}

/// Label stored in the stamp (`slabel`), if any.
pub fn supply_label_from_stamp(stamp: &SupplyStamp) -> Option<String> {
    stamp
        .extra
        .get("slabel")
        .filter(|label| !label.trim().is_empty())
        .cloned()
}

/// Whether the stamp carries an entered supply.
///
/// The drawing import writes `unset=1` for a feed-in the drawing does not
/// describe (no stored pressure/pump curve). Any normal `SPRI_SUPPLY_APPLY`
/// writes a fresh stamp without the key, so entering the supply clears it.
pub fn supply_defined_from_stamp(stamp: &SupplyStamp) -> bool {
    stamp.extra.get("unset").map(String::as_str) != Some("1")
}

/// Stamp key that marks a feed-in whose supply value was never entered.
pub const SUPPLY_UNSET_KEY: &str = "unset";

// ---------------------------------------------------------------------------
// Dialog
// ---------------------------------------------------------------------------

/// Build the supply dialog for the current values and available catalog pumps.
///
/// `group` is the pump group currently shown in the second-step choice; when
/// the user picks another group and submits, the caller re-opens the dialog
/// with that group so the pump list is loaded for it.
pub fn supply_dialog(
    current: &SupplyParams,
    pumps: &[PumpChoice],
    group: &str,
    error: Option<&str>,
) -> DialogDef {
    let units = crate::units::current();
    let mut dialog = DialogDef::new(t("supply.supply")).width(660.0);
    if let Some(error) = error {
        dialog = dialog.with_control(DialogControl::InfoText {
            text: format!("⚠ {error}"),
            align_h: None,
        });
    }
    let groups = pump_groups(pumps);
    let active_group = if groups.iter().any(|existing| existing == group) {
        group.to_string()
    } else {
        default_pump_group(pumps, "", "").unwrap_or_default()
    };
    let group_pumps = pumps_in_group(pumps, &active_group);
    let pump_index = match current {
        SupplyParams::Pump {
            pump_id, pump_name, ..
        } => group_pumps
            .iter()
            .position(|pump| pump.id == *pump_id && pump.name == *pump_name)
            .map(|index| index + 1)
            .unwrap_or(0),
        _ => 0,
    };
    let kind_index = current.kind_index();
    let pump_options = {
        let mut options = vec![t("supply.manual_curve_q_h_points").to_string()];
        options.extend(group_pumps.iter().map(PumpChoice::label));
        options
    };
    let mut rows = vec![DialogControl::Choice {
        id: "kind".to_string(),
        label: t("supply.supply_kind").to_string(),
        options: vec![
            t("supply.fixed_pressure").to_string(),
            t("supply.water_main_flow_test").to_string(),
            t("supply.pump_from_catalog_manual_curve").to_string(),
            t("supply.tank_with_water_level").to_string(),
        ],
        default_index: kind_index,
    }];

    // Only the controls of the chosen kind: the host's modal dialogs do not
    // scroll, so a dialog containing every kind's fields is cut off at the
    // bottom. Picking another kind re-opens this dialog with that kind's
    // fields (`SupplyParams::for_kind`).
    match current {
        SupplyParams::Fixed { pressure_bar } => {
            rows.push(DialogControl::Number {
                id: "pressure".to_string(),
                label: unit_label("supply.fixed_pressure_bar_2", units, Quantity::Pressure),
                default: units.to_display(Quantity::Pressure, *pressure_bar),
                min: units.to_display_opt(Quantity::Pressure, Some(0.0)),
                max: units.to_display_opt(Quantity::Pressure, None),
                step: Some(0.1),
            });
        }
        SupplyParams::MainTest {
            static_bar,
            residual_bar,
            test_flow_lpm,
            elevation_m,
        } => {
            rows.push(DialogControl::Number {
                id: "ps".to_string(),
                label: unit_label(
                    "supply.main_test_static_pressure_ps",
                    units,
                    Quantity::Pressure,
                ),
                default: units.to_display(Quantity::Pressure, *static_bar),
                min: units.to_display_opt(Quantity::Pressure, Some(0.0)),
                max: units.to_display_opt(Quantity::Pressure, None),
                step: Some(0.1),
            });
            rows.push(DialogControl::Number {
                id: "pr".to_string(),
                label: unit_label(
                    "supply.main_test_residual_pressure_pr",
                    units,
                    Quantity::Pressure,
                ),
                default: units.to_display(Quantity::Pressure, *residual_bar),
                min: units.to_display_opt(Quantity::Pressure, Some(0.0)),
                max: units.to_display_opt(Quantity::Pressure, None),
                step: Some(0.1),
            });
            rows.push(DialogControl::Number {
                id: "qr".to_string(),
                label: unit_label("supply.main_test_flow_qr_l", units, Quantity::Flow),
                default: units.to_display(Quantity::Flow, *test_flow_lpm),
                min: units.to_display_opt(Quantity::Flow, Some(0.0)),
                max: units.to_display_opt(Quantity::Flow, None),
                step: Some(10.0),
            });
            rows.push(DialogControl::Number {
                id: "dz".to_string(),
                label: unit_label(
                    "supply.test_point_elevation_above_connection",
                    units,
                    Quantity::Length,
                ),
                default: units.to_display(Quantity::Length, *elevation_m),
                min: units.to_display_opt(Quantity::Length, None),
                max: units.to_display_opt(Quantity::Length, None),
                step: Some(0.1),
            });
        }
        SupplyParams::Tank { level_m } => {
            rows.push(DialogControl::Number {
                id: "tank_level".to_string(),
                label: unit_label("supply.tank_water_level_above_the", units, Quantity::Length),
                default: units.to_display(Quantity::Length, *level_m),
                min: units.to_display_opt(Quantity::Length, Some(0.0)),
                max: units.to_display_opt(Quantity::Length, None),
                step: Some(0.1),
            });
        }
        SupplyParams::Pump {
            suction_bar,
            tank_level_m,
            curve_lpm_bar,
            ..
        } => {
            if groups.len() > 1 {
                let default_group = groups
                    .iter()
                    .position(|existing| existing == &active_group)
                    .unwrap_or(0);
                rows.push(DialogControl::Choice {
                    id: "pump_group".to_string(),
                    label: t("supply.pump_group_manufacturer").to_string(),
                    options: groups.clone(),
                    default_index: default_group,
                });
            }
            rows.push(DialogControl::Choice {
                id: "pump".to_string(),
                label: t("supply.pump_4").to_string(),
                options: pump_options,
                default_index: pump_index,
            });
            rows.push(DialogControl::Choice {
                id: "suction_mode".to_string(),
                label: t("supply.suction_side").to_string(),
                options: vec![
                    t("supply.pressure_bar").to_string(),
                    t("supply.tank_water_level_above_pump").to_string(),
                ],
                default_index: usize::from(tank_level_m.is_some()),
            });
            rows.push(DialogControl::Number {
                id: "suction_bar".to_string(),
                label: unit_label(
                    "supply.suction_pressure_bar_above_pump",
                    units,
                    Quantity::Pressure,
                ),
                default: units.to_display(Quantity::Pressure, *suction_bar),
                min: units.to_display_opt(Quantity::Pressure, None),
                max: units.to_display_opt(Quantity::Pressure, None),
                step: Some(0.1),
            });
            rows.push(DialogControl::Number {
                id: "level_m".to_string(),
                label: unit_label(
                    "supply.tank_water_level_above_pump_2",
                    units,
                    Quantity::Length,
                ),
                default: units.to_display(Quantity::Length, tank_level_m.unwrap_or(0.0)),
                min: units.to_display_opt(Quantity::Length, None),
                max: units.to_display_opt(Quantity::Length, None),
                step: Some(0.1),
            });
            rows.push(crate::features::curve_svg::pump_chart_control(
                "curve",
                units,
                &crate::features::curve_svg::PumpChart {
                    curve: curve_lpm_bar,
                    ..Default::default()
                },
            ));
            if pump_index == 0 {
                rows.push(DialogControl::Button {
                    id: "redraw".to_string(),
                    label: t("pump.update_curve").to_string(),
                    action: None,
                    align_h: None,
                    width: None,
                });
                // Manual curve: the editable Q/H table, base curve without the
                // suction shift (re-applying must not shift twice).
                let base: Vec<(f64, f64)> = curve_lpm_bar
                    .iter()
                    .map(|(flow, pressure)| (*flow, pressure - *suction_bar))
                    .collect();
                rows.push(DialogControl::Table {
                    id: "points".to_string(),
                    label: Some(tf(
                        "supply.pump_curve_q_l_min",
                        &[
                            ("flow_unit", &units.unit(Quantity::Flow)),
                            ("pressure_unit", &units.unit(Quantity::Pressure)),
                        ],
                    )),
                    headers: vec![
                        unit_label("supply.q_l_min", units, Quantity::Flow),
                        unit_label("supply.h_bar", units, Quantity::Pressure),
                    ],
                    rows: base
                        .iter()
                        .map(|(flow, pressure)| {
                            vec![
                                units.format_value(Quantity::Flow, *flow, 3),
                                units.format_value(Quantity::Pressure, *pressure, 3),
                            ]
                        })
                        .collect(),
                    allow_add: true,
                    allow_delete: true,
                });
            } else if let Some(pump) = group_pumps.get(pump_index - 1) {
                // Catalog pump: read-only curve, no editable table.
                let mut text = tf("supply.catalog_pump_curve_q_h", &[("name", &pump.label())]);
                for (flow, head) in &pump.points_lpm_bar {
                    text.push_str(&format!(
                        "\n{} {} / {} {}",
                        units.format_value(Quantity::Flow, *flow, 0),
                        units.unit(Quantity::Flow),
                        units.format_value(Quantity::Pressure, *head, 2),
                        units.unit(Quantity::Pressure)
                    ));
                }
                rows.push(DialogControl::InfoText {
                    text,
                    align_h: None,
                });
            }
        }
    }
    rows.push(DialogControl::InfoText {
        text: t("supply.only_the_fields_of_the").to_string(),
        align_h: None,
    });
    dialog.rows = rows
        .into_iter()
        .map(ocs_plugin_api::dialog::DialogRow::single)
        .collect();
    dialog
}

pub(crate) fn default_manual_curve() -> Vec<(f64, f64)> {
    vec![(0.0, 4.0), (1000.0, 3.0), (2000.0, 1.5)]
}

/// Apply a submitted supply dialog.
pub fn supply_params_from_values(
    values: &std::collections::HashMap<String, DialogValue>,
    current: &SupplyParams,
    pumps: &[PumpChoice],
) -> Result<SupplyParams, SupplyError> {
    let units = crate::units::current();
    let kind = choice_index(values, "kind").unwrap_or_else(|| current.kind_index());
    match kind {
        0 => {
            let pressure_bar = number_si(values, "pressure", units, Quantity::Pressure)
                .or(match current {
                    SupplyParams::Fixed { pressure_bar } => Some(*pressure_bar),
                    _ => None,
                })
                .unwrap_or(4.0);
            let params = SupplyParams::Fixed { pressure_bar };
            params.validate()?;
            Ok(params)
        }
        1 => {
            let (fallback_ps, fallback_pr, fallback_qr, fallback_dz) = match current {
                SupplyParams::MainTest {
                    static_bar,
                    residual_bar,
                    test_flow_lpm,
                    elevation_m,
                } => (*static_bar, *residual_bar, *test_flow_lpm, *elevation_m),
                _ => (6.0, 4.0, 1000.0, 0.0),
            };
            let static_bar =
                number_si(values, "ps", units, Quantity::Pressure).unwrap_or(fallback_ps);
            let residual_bar =
                number_si(values, "pr", units, Quantity::Pressure).unwrap_or(fallback_pr);
            let test_flow_lpm =
                number_si(values, "qr", units, Quantity::Flow).unwrap_or(fallback_qr);
            let elevation_m =
                number_si(values, "dz", units, Quantity::Length).unwrap_or(fallback_dz);
            let params = SupplyParams::MainTest {
                static_bar,
                residual_bar,
                test_flow_lpm,
                elevation_m,
            };
            params.validate()?;
            Ok(params)
        }
        2 => {
            let pump_choice = choice_index(values, "pump").unwrap_or(0);
            let suction_tank = choice_index(values, "suction_mode") == Some(1);
            let tank_level_m = suction_tank
                .then(|| number_si(values, "level_m", units, Quantity::Length).unwrap_or(0.0));
            let suction_bar = match tank_level_m {
                Some(level_m) => level_m * HEAD_BAR_PER_M,
                None => number_si(values, "suction_bar", units, Quantity::Pressure).unwrap_or(0.0),
            };

            let (pump_id, pump_name, base_curve) = match pump_choice {
                0 => {
                    let points = parse_table(values.get("points"))?;
                    (String::new(), String::new(), points)
                }
                index => {
                    let pump = pumps.get(index - 1).ok_or(SupplyError::EmptyPumpCurve)?;
                    if pump.points_lpm_bar.len() < 2 {
                        return Err(SupplyError::EmptyPumpCurve);
                    }
                    (
                        pump.id.clone(),
                        pump.name.clone(),
                        pump.points_lpm_bar.clone(),
                    )
                }
            };
            let curve_lpm_bar = shift_curve(&base_curve, suction_bar);
            let params = SupplyParams::Pump {
                pump_id,
                pump_name,
                suction_bar,
                tank_level_m,
                curve_lpm_bar,
            };
            params.validate()?;
            Ok(params)
        }
        3 => {
            let level_m = number_si(values, "tank_level", units, Quantity::Length)
                .or(match current {
                    SupplyParams::Tank { level_m } => Some(*level_m),
                    _ => None,
                })
                .unwrap_or(0.0);
            let params = SupplyParams::Tank { level_m };
            params.validate()?;
            Ok(params)
        }
        _ => Ok(SupplyParams::Fixed { pressure_bar: 4.0 }),
    }
}

/// A choice or button event in the open supply dialog (kind, pump group, pump, Update curve):
/// the parameters and pump group the rebuilt dialog shows, or `None` when the event changes
/// nothing the dialog shows. Choices act at once, so OK only confirms what is shown.
pub fn supply_dialog_event(
    event: &ocs_plugin_api::dialog::DialogEvent,
    params: &SupplyParams,
    pumps: &[PumpChoice],
    group: &str,
) -> Option<(SupplyParams, String)> {
    let values = &event.current_values;
    match event.control_id.as_str() {
        "kind" => {
            let kind = choice_index(values, "kind")?;
            (kind != params.kind_index())
                .then(|| (SupplyParams::for_kind(kind, params), group.to_string()))
        }
        "pump_group" => {
            let new_group = pump_group_from_values(values, pumps)?;
            if new_group == group {
                return None;
            }
            // Show the group's first pump.
            let mut picked = values.clone();
            picked.insert(
                "pump".to_string(),
                DialogValue::Choice {
                    index: 1,
                    text: String::new(),
                },
            );
            let group_pumps = pumps_in_group(pumps, &new_group);
            let next = supply_params_from_values(&picked, params, &group_pumps)
                .unwrap_or_else(|_| params.clone());
            Some((next, new_group))
        }
        "pump" | "redraw" => {
            let group_pumps = pumps_in_group(pumps, group);
            let chosen = choice_index(values, "pump").unwrap_or(0);
            let next = match supply_params_from_values(values, params, &group_pumps) {
                Ok(next) => next,
                // Switching to the manual curve: start from the shown curve's points.
                Err(_) if chosen == 0 => match params {
                    SupplyParams::Pump {
                        suction_bar,
                        tank_level_m,
                        curve_lpm_bar,
                        ..
                    } => SupplyParams::Pump {
                        pump_id: String::new(),
                        pump_name: String::new(),
                        suction_bar: *suction_bar,
                        tank_level_m: *tank_level_m,
                        curve_lpm_bar: curve_lpm_bar.clone(),
                    },
                    other => other.clone(),
                },
                Err(_) => return None,
            };
            Some((next, group.to_string()))
        }
        _ => None,
    }
}

/// Check pump-curve points (`Q l/min`, `H bar`): every coordinate finite, the
/// flows non-negative and strictly increasing.
///
/// The dialog's table parser and [`SupplyParams::validate`] both use this, so
/// the rule exists once.
fn validate_curve_points(points: &[(f64, f64)]) -> Result<(), SupplyError> {
    for (flow, pressure) in points {
        if !flow.is_finite() || !pressure.is_finite() {
            return Err(SupplyError::NotFinite(t("supply.pump_curve_point")));
        }
        if *flow < 0.0 {
            return Err(SupplyError::PumpFlowOrder);
        }
    }
    for pair in points.windows(2) {
        if pair[1].0 <= pair[0].0 {
            return Err(SupplyError::PumpFlowOrder);
        }
    }
    Ok(())
}

/// Parse the pump-curve table typed in the session's display units into SI
/// `(l/min, bar)` points.
pub(crate) fn parse_table(values: Option<&DialogValue>) -> Result<Vec<(f64, f64)>, SupplyError> {
    let units = crate::units::current();
    let Some(DialogValue::Table(rows)) = values else {
        return Err(SupplyError::PumpPointCount);
    };
    let mut points = Vec::new();
    for row in rows {
        if row.len() < 2 || row.iter().all(|cell| cell.trim().is_empty()) {
            continue;
        }
        let flow = crate::units::parse_number(&row[0]);
        let pressure = crate::units::parse_number(&row[1]);
        let (Some(flow), Some(pressure)) = (flow, pressure) else {
            return Err(SupplyError::NotFinite(t("supply.pump_curve_point")));
        };
        if !flow.is_finite() || !pressure.is_finite() {
            return Err(SupplyError::NotFinite(t("supply.pump_curve_point")));
        }
        points.push((
            units.from_display(Quantity::Flow, flow),
            units.from_display(Quantity::Pressure, pressure),
        ));
    }
    if !(3..=6).contains(&points.len()) {
        return Err(SupplyError::PumpPointCount);
    }
    points.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    validate_curve_points(&points)?;
    Ok(points)
}

// ---------------------------------------------------------------------------
// Command payload
// ---------------------------------------------------------------------------

/// Encode supply parameters for the internal `SPRI_SUPPLY_APPLY` command.
pub fn encode_supply_params(params: &SupplyParams) -> String {
    match params {
        SupplyParams::Fixed { pressure_bar } => format!("fixed;{pressure_bar}"),
        SupplyParams::Tank { level_m } => format!("tank;{level_m}"),
        SupplyParams::MainTest {
            static_bar,
            residual_bar,
            test_flow_lpm,
            elevation_m,
        } => format!("main;{static_bar};{residual_bar};{test_flow_lpm};{elevation_m}"),
        SupplyParams::Pump {
            pump_id,
            pump_name,
            suction_bar,
            tank_level_m,
            curve_lpm_bar,
        } => {
            let level = tank_level_m
                .map(|level| level.to_string())
                .unwrap_or_default();
            let curve = curve_lpm_bar
                .iter()
                .map(|(flow, pressure)| format!("{flow}:{pressure}"))
                .collect::<Vec<_>>()
                .join(",");
            format!(
                "pump;{};{};{};{};{}",
                sanitize_field(pump_id),
                sanitize_field(pump_name),
                suction_bar,
                level,
                curve
            )
        }
    }
}

/// Decode the internal `SPRI_SUPPLY_APPLY` parameter prefix.
pub fn decode_supply_params(text: &str) -> Result<SupplyParams, String> {
    let fields: Vec<&str> = text.split(';').collect();
    // Every decoded supply goes through the dialog's validation.
    let checked = |params: SupplyParams| {
        params.validate().map_err(|error| error.to_string())?;
        Ok(params)
    };
    match fields.first().copied().unwrap_or("") {
        "fixed" => {
            let pressure = fields
                .get(1)
                .ok_or_else(|| t("supply.missing_pressure").to_string())?
                .parse::<f64>()
                .map_err(|_| t("supply.invalid_pressure").to_string())?;
            checked(SupplyParams::Fixed {
                pressure_bar: pressure,
            })
        }
        "tank" => {
            let level_m = fields
                .get(1)
                .ok_or_else(|| t("supply.missing_tank_level").to_string())?
                .parse::<f64>()
                .map_err(|_| t("supply.invalid_tank_level").to_string())?;
            checked(SupplyParams::Tank { level_m })
        }
        "main" => {
            let parse = |index: usize, name: &str| {
                fields
                    .get(index)
                    .ok_or_else(|| tf("supply.missing", &[("name", &name)]))?
                    .parse::<f64>()
                    .map_err(|_| tf("supply.invalid", &[("name", &name)]))
            };
            checked(SupplyParams::MainTest {
                static_bar: parse(1, "ps")?,
                residual_bar: parse(2, "pr")?,
                test_flow_lpm: parse(3, "Qr")?,
                elevation_m: fields
                    .get(4)
                    .map(|value| value.parse::<f64>())
                    .transpose()
                    .map_err(|_| t("supply.invalid_z").to_string())?
                    .unwrap_or(0.0),
            })
        }
        "pump" => {
            let curve_text = fields.get(5).copied().unwrap_or("");
            let mut curve = Vec::new();
            for point in curve_text.split(',').filter(|point| !point.is_empty()) {
                let (flow, pressure) = point.split_once(':').ok_or_else(|| {
                    tf(
                        "supply.invalid_pump_curve_point",
                        &[("point", &format!("{:?}", point))],
                    )
                })?;
                curve.push((
                    flow.parse::<f64>()
                        .map_err(|_| t("supply.invalid_pump_flow").to_string())?,
                    pressure
                        .parse::<f64>()
                        .map_err(|_| t("supply.invalid_pump_pressure").to_string())?,
                ));
            }
            checked(SupplyParams::Pump {
                pump_id: fields.get(1).copied().unwrap_or("").to_string(),
                pump_name: fields.get(2).copied().unwrap_or("").to_string(),
                suction_bar: fields
                    .get(3)
                    .and_then(|value| value.parse::<f64>().ok())
                    .unwrap_or(0.0),
                tank_level_m: fields
                    .get(4)
                    .filter(|value| !value.is_empty())
                    .and_then(|value| value.parse::<f64>().ok()),
                curve_lpm_bar: curve,
            })
        }
        // Backwards compatibility with the old `pressure|point` payload.
        other => other
            .parse::<f64>()
            .map(|pressure_bar| SupplyParams::Fixed { pressure_bar })
            .map_err(|_| t("supply.invalid_supply_parameters").to_string())
            .and_then(checked),
    }
}

fn sanitize_field(text: &str) -> String {
    text.chars()
        .map(|character| match character {
            ';' | ',' | '|' | ':' | '\n' | '\t' => '_',
            other => other,
        })
        .collect()
}

fn truncate(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

// ---------------------------------------------------------------------------
// Pump catalog discovery
// ---------------------------------------------------------------------------

/// Load the pump choices the dialog offers.
///
/// The user catalog managed by `SPRI_PUMPCAT`
/// (`~/.config/OpenSprink/pumps.json`) is authoritative and is read first.
/// Only when it holds no pumps does this fall back to:
///
/// 1. `SPRI_PUMP_CATALOG` (path to `PUMPKENN.dat` or a native pump-catalog JSON),
/// 2. `PUMPKENN.dat` next to the active drawing.
///
/// The plugin manages its own catalog and does not depend on an external
/// `PUMPKENN.dat`. No file found
/// simply means the dialog shows the manual curve table.
pub fn load_pump_choices(host: Option<&dyn ocs_plugin_api::host::HostApi>) -> Vec<PumpChoice> {
    let user = crate::features::pump_catalog::load_user_catalog();
    if !user.pumps.is_empty() {
        return pump_choices(&user);
    }
    let Some(path) = pump_catalog_path(host) else {
        return Vec::new();
    };
    let Ok(bytes) = std::fs::read(&path) else {
        return Vec::new();
    };
    match read_catalog(&bytes) {
        Ok(catalog) => pump_choices(&catalog),
        Err(_) => Vec::new(),
    }
}

fn pump_choices(catalog: &PumpCatalog) -> Vec<PumpChoice> {
    catalog
        .pumps
        .iter()
        .map(|pump| PumpChoice {
            id: pump.id.to_string(),
            name: pump.notes.clone(),
            group: catalog.group_label(pump).unwrap_or_default().to_string(),
            points_lpm_bar: pump.curve_points_l_min_bar(),
        })
        .filter(|pump| pump.points_lpm_bar.len() >= 2)
        .collect()
}

/// Distinct non-empty pump groups in catalog order (for the two-step choice).
pub fn pump_groups(pumps: &[PumpChoice]) -> Vec<String> {
    let mut groups = Vec::new();
    for pump in pumps {
        let group = pump.group.trim();
        if !group.is_empty() && !groups.iter().any(|existing| existing == group) {
            groups.push(group.to_string());
        }
    }
    groups
}

/// The group of the currently selected pump, or the first catalog group.
pub fn default_pump_group(pumps: &[PumpChoice], pump_id: &str, pump_name: &str) -> Option<String> {
    let groups = pump_groups(pumps);
    let current = pumps
        .iter()
        .find(|pump| pump.id == pump_id && pump.name == pump_name)
        .map(|pump| pump.group.clone());
    current
        .filter(|group| groups.iter().any(|existing| existing == group))
        .or_else(|| groups.first().cloned())
}

/// Pumps belonging to `group` (all pumps when the group is unknown/empty).
pub fn pumps_in_group(pumps: &[PumpChoice], group: &str) -> Vec<PumpChoice> {
    if group.trim().is_empty() {
        return pumps.to_vec();
    }
    pumps
        .iter()
        .filter(|pump| pump.group == group)
        .cloned()
        .collect()
}

/// Read the selected group from a submitted pump/group dialog.
pub fn pump_group_from_values(
    values: &std::collections::HashMap<String, DialogValue>,
    pumps: &[PumpChoice],
) -> Option<String> {
    let groups = pump_groups(pumps);
    let index = choice_index(values, "pump_group")?;
    groups.get(index).cloned()
}

fn pump_catalog_path(host: Option<&dyn ocs_plugin_api::host::HostApi>) -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("SPRI_PUMP_CATALOG") {
        let path = PathBuf::from(path);
        if path.is_file() {
            return Some(path);
        }
    }
    if let Some(host) = host {
        if let Some(document) = host.document_path(host.tab_id()) {
            if let Some(parent) = document.parent() {
                let candidate = parent.join("PUMPKENN.dat");
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }
    None
}

fn read_catalog(bytes: &[u8]) -> Result<PumpCatalog, String> {
    let body = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    match body
        .iter()
        .find(|byte| !byte.is_ascii_whitespace())
        .copied()
    {
        Some(b'{') => {
            let text = std::str::from_utf8(body).map_err(|error| error.to_string())?;
            PumpCatalog::from_json(text).map_err(|error| error.to_string())
        }
        Some(b'[') => pump_file::read(bytes).map_err(|error| error.to_string()),
        _ => Err(t("pcat.not_a_pump_catalog").to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::persist::{EntityStamp, SupplyKindToken};

    fn stamp(params: &SupplyParams) -> SupplyStamp {
        SupplyStamp {
            id: spri_model::SupplyId::new(),
            kind: Some(params.kind_token()),
            extra: params.to_extra(),
        }
    }

    #[test]
    fn main_test_curve_has_thirteen_points_and_hits_pr_at_qr() {
        let curve = main_test_curve(6.0, 4.0, 1000.0, 0.0);
        assert_eq!(curve.len(), MAIN_TEST_CURVE_POINTS);
        assert_eq!(curve.first().map(|point| point.0), Some(0.0));
        assert_eq!(curve.last().map(|point| point.0), Some(1500.0));
        let at_qr = curve
            .iter()
            .find(|(flow, _)| (*flow - 1000.0).abs() < 1e-9)
            .expect("curve contains Qr");
        assert!((at_qr.1 - 4.0).abs() < 1e-12);
    }

    #[test]
    fn main_test_curve_subtracts_static_head() {
        let curve = main_test_curve(6.0, 4.0, 1000.0, 2.0);
        let at_qr = curve
            .iter()
            .find(|(flow, _)| (*flow - 1000.0).abs() < 1e-9)
            .expect("curve contains Qr");
        assert!((at_qr.1 - (4.0 - 0.0981 * 2.0)).abs() < 1e-12);
    }

    #[test]
    fn each_supply_kind_round_trips_through_the_stamp() {
        let cases = [
            SupplyParams::Fixed { pressure_bar: 4.5 },
            SupplyParams::MainTest {
                static_bar: 6.2,
                residual_bar: 3.9,
                test_flow_lpm: 1200.0,
                elevation_m: 1.5,
            },
            SupplyParams::Pump {
                pump_id: "17".to_string(),
                pump_name: "Test pump".to_string(),
                suction_bar: 0.49,
                tank_level_m: Some(5.0),
                curve_lpm_bar: vec![(0.0, 5.5), (500.0, 4.5), (1000.0, 2.5)],
            },
        ];
        for params in cases {
            let stamp = stamp(&params);
            let record = EntityStamp::Supply(stamp.clone()).to_record();
            let back = EntityStamp::from_record(&record).expect("stamp parses");
            let EntityStamp::Supply(back) = back else {
                panic!("expected supply stamp");
            };
            assert_eq!(SupplyParams::from_stamp(&back), Some(params));
        }
    }

    #[test]
    fn old_fixed_stamp_without_new_keys_still_loads() {
        let mut extra = BTreeMap::new();
        extra.insert("p".to_string(), "3.25".to_string());
        let stamp = SupplyStamp {
            id: spri_model::SupplyId::new(),
            kind: Some(SupplyKindToken::Fixed),
            extra,
        };
        assert_eq!(
            SupplyParams::from_stamp(&stamp),
            Some(SupplyParams::Fixed { pressure_bar: 3.25 })
        );
    }

    #[test]
    fn pump_curve_is_shifted_by_suction_pressure() {
        let base = vec![(0.0, 4.0), (1000.0, 2.0)];
        let shifted = shift_curve(&base, 0.5);
        assert_eq!(shifted, vec![(0.0, 4.5), (1000.0, 2.5)]);
    }

    #[test]
    fn manual_pump_dialog_prefill_does_not_double_shift() {
        let current = SupplyParams::Pump {
            pump_id: String::new(),
            pump_name: String::new(),
            suction_bar: 0.5,
            tank_level_m: None,
            curve_lpm_bar: vec![(0.0, 4.5), (500.0, 3.5), (1000.0, 2.5)],
        };
        let dialog = supply_dialog(&current, &[], "", None);
        let rows = dialog
            .rows
            .iter()
            .flat_map(|row| &row.controls)
            .find_map(|control| match control {
                DialogControl::Table { rows, .. } => Some(rows.clone()),
                _ => None,
            })
            .expect("manual curve table");
        assert_eq!(rows[0], vec!["0.000".to_string(), "4.000".to_string()]);

        let mut values = std::collections::HashMap::new();
        values.insert(
            "kind".to_string(),
            DialogValue::Choice {
                index: 2,
                text: "Pump".to_string(),
            },
        );
        values.insert(
            "pump".to_string(),
            DialogValue::Choice {
                index: 0,
                text: "Manual".to_string(),
            },
        );
        values.insert(
            "suction_mode".to_string(),
            DialogValue::Choice {
                index: 0,
                text: "Pressure".to_string(),
            },
        );
        values.insert("suction_bar".to_string(), DialogValue::Number(0.5));
        values.insert("points".to_string(), DialogValue::Table(rows));
        let back = supply_params_from_values(&values, &current, &[]).expect("valid pump");
        assert_eq!(back, current);
    }

    #[test]
    fn command_payload_round_trips_each_kind() {
        let cases = [
            SupplyParams::Fixed { pressure_bar: 4.5 },
            SupplyParams::MainTest {
                static_bar: 6.0,
                residual_bar: 4.0,
                test_flow_lpm: 1000.0,
                elevation_m: 0.5,
            },
            SupplyParams::Pump {
                pump_id: "17".to_string(),
                pump_name: "Test pump".to_string(),
                suction_bar: 0.5,
                tank_level_m: None,
                curve_lpm_bar: vec![(0.0, 4.5), (1000.0, 2.5)],
            },
        ];
        for params in cases {
            let text = encode_supply_params(&params);
            assert_eq!(decode_supply_params(&text), Ok(params));
        }
    }
}

#[cfg(test)]
mod decimal_comma_tests {
    use super::{supply_dialog, supply_dialog_event, PumpChoice, SupplyParams};
    use ocs_plugin_api::dialog::{DialogControl, DialogValue};

    #[test]
    fn pump_table_reads_cells_written_with_a_german_decimal_comma() {
        // The table is filled through `units::format_value`, which writes a
        // comma in German; reading it back must not fail.
        let table = DialogValue::Table(vec![
            vec!["0,000".to_string(), "4,500".to_string()],
            vec!["600.0".to_string(), "3,25".to_string()],
            vec!["1200,5".to_string(), "1.5".to_string()],
        ]);
        let points = super::parse_table(Some(&table)).expect("parsed");
        assert_eq!(points.len(), 3);
        assert!(
            (points[0].1
                - crate::units::current().from_display(crate::units::Quantity::Pressure, 4.5))
            .abs()
                < 1e-9
        );
    }

    #[test]
    fn supply_dialog_choices_act_at_once() {
        use ocs_plugin_api::dialog::DialogEvent;
        let pumps = vec![
            PumpChoice {
                id: "1".into(),
                name: "A".into(),
                group: "G1".into(),
                points_lpm_bar: vec![(0.0, 8.0), (1000.0, 7.0), (2000.0, 5.0)],
            },
            PumpChoice {
                id: "2".into(),
                name: "B".into(),
                group: "G2".into(),
                points_lpm_bar: vec![(0.0, 9.0), (1000.0, 8.0), (2000.0, 6.0)],
            },
        ];
        let event = |id: &str, values: Vec<(&str, DialogValue)>| DialogEvent {
            control_id: id.to_string(),
            action: "change".to_string(),
            value: None,
            current_values: values
                .into_iter()
                .map(|(key, value)| (key.to_string(), value))
                .collect(),
        };
        let choice = |index| DialogValue::Choice {
            index,
            text: String::new(),
        };
        // Kind: fixed pressure → pump.
        let fixed = SupplyParams::Fixed { pressure_bar: 4.0 };
        let (pump, group) = supply_dialog_event(
            &event("kind", vec![("kind", choice(2))]),
            &fixed,
            &pumps,
            "G1",
        )
        .expect("kind change");
        assert_eq!(pump.kind_index(), 2);
        assert_eq!(group, "G1");
        // Group G2 shows its first pump with its curve.
        let (next, group) = supply_dialog_event(
            &event(
                "pump_group",
                vec![("kind", choice(2)), ("pump_group", choice(1))],
            ),
            &pump,
            &pumps,
            "G1",
        )
        .expect("group change");
        assert_eq!(group, "G2");
        match next {
            SupplyParams::Pump {
                pump_id,
                curve_lpm_bar,
                ..
            } => {
                assert_eq!(pump_id, "2");
                assert_eq!(curve_lpm_bar[0], (0.0, 9.0));
            }
            other => panic!("{other:?}"),
        }
        // The dialog of a pump supply carries the curve chart.
        let dialog = supply_dialog(&pump, &pumps, "G1", None);
        assert!(dialog
            .rows
            .iter()
            .flat_map(|row| &row.controls)
            .any(|control| matches!(control, DialogControl::Svg { id, .. } if id == "curve")));
    }
}
