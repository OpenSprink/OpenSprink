//! Pricing: every hydraulic number of a model element.
//!
//! The one place that decides inner diameters, C-factors and roughness, fitting and valve
//! equivalent lengths (with the `k_C` correction and the valve column by system type), reducers,
//! custom fittings and element-stored totals, and where each valve and pump sits. The engine
//! ([`crate::engine`]), the report, the Properties panel and the DAT exporter all read from here.
//!
//! # Precedence (a value stored on an element always wins)
//! element value → selected pipe series → project table → error (never another series' value).
//!
//! # Rules
//! * **Lengths**: `L = L_geom + Sonderlänge + custom + reducers + (Σ count·eq(dn, kind))·k_C`,
//!   `k_C = (C/120)^1.85` under Hazen–Williams when [`CalcOptions::apply_c_correction`] is on; an
//!   element-stored total (`Pipe::fittings_length_override`) replaces
//!   the table-priced fittings, the inline valve and the reducers.
//! * **Valve column by system type**: `Ventil` counts priced with
//!   [`CalcOptions::valve_kind`] → `N_`/`R_`/`P_`; a hydrant system has no column (0 m).
//! * **Zero-length auto-fill** `L = 2.54e-06·|D[mm]|^2.17` for a pipe that carries fittings but
//!   prices to 0 m.
//!
//! German: *Zuleitung* (supply pipe), *Äquivalentlänge* (equivalent length), *Sonderlänge*
//! (special length).

use std::collections::BTreeMap;

use spri_hydraulics::laws;
use spri_hydraulics::pump::PumpCurve;
use spri_hydraulics::types::{Fluid, FrictionModel, HwForm};
use spri_model::ids::{NodeId, PipeId, PumpId, ValveId};
use spri_model::network::{FittingKind, Network, Pipe, Pump, Valve, ValveKind};
use spri_model::{FrictionMethod, PipeVariantSnapshot, Project, ProjectTables};

use crate::options::CalcOptions;
use crate::{CalcError, MissingSeriesRow};

/// A pipe is an **ideal connector** when it can carry no loss: no geometric
/// length, no Sonderlänge, no fittings, no custom fitting, no reducer length
/// and no element-stored fitting length (e.g. zero-length supply stubs).
///
/// Every loss source [`pipe_hydraulic_length_with_valve`] prices must be zero,
/// otherwise merging the pipe away silently drops it.
/// `fittings_length_override = Some(0)` is still lossless and may merge.
pub(crate) fn is_ideal_connector(pipe: &Pipe) -> bool {
    let custom_m: f64 = pipe
        .custom_fittings
        .iter()
        .map(spri_model::CustomFitting::total_length_m)
        .sum();
    pipe.length.m() == 0.0
        && pipe.extra_equivalent_length.m() == 0.0
        && pipe.fittings.is_empty()
        && custom_m == 0.0
        && pipe.reducer_equivalent_length.m() == 0.0
        && pipe
            .fittings_length_override
            .map_or(true, |stored| stored.m() == 0.0)
}

/// The zero-length auto-fill `L = 2.54e-06·|D|^2.17` (D in mm, L in m)
/// for pipes whose assembled length is 0.
pub(crate) fn zero_length_auto_fill_m(diameter_mm: f64) -> f64 {
    2.54e-6 * diameter_mm.abs().powf(2.17)
}

/// Hazen–Williams constant form per compatibility profile.
fn hw_form(opts: &CalcOptions) -> HwForm {
    match opts.profile {
        spri_hydraulics::CompatProfile::Classic2009
        | spri_hydraulics::CompatProfile::Production => HwForm::TruncatedConstant,
        spri_hydraulics::CompatProfile::Exact => HwForm::Vds,
        spri_hydraulics::CompatProfile::GgaComparison => HwForm::GgaComparison,
    }
}

/// The project's friction law, resolved once per network build.
///
/// Hazen–Williams uses each pipe's C; Darcy–Weisbach (Colebrook–White) uses the
/// fluid's density and kinematic viscosity and each pipe's roughness ε (the
/// pipe override, else the project default).
/// Power law (foam premix) uses the fitted `n`/`K` and the premix density
/// (`spri-hydraulics::laws::power_law_*`).
pub(crate) struct FrictionLaw {
    form: HwForm,
    /// `Some` in Darcy–Weisbach mode.
    darcy: Option<(Fluid, f64)>,
    /// `(n, K [Pa·sⁿ], ρ [kg/m³])` in power-law mode.
    power_law: Option<(f64, f64, f64)>,
}

impl FrictionLaw {
    pub(crate) fn new(project: &Project, opts: &CalcOptions) -> Result<Self, CalcError> {
        let mut darcy = None;
        let mut power_law = None;
        match opts
            .friction_method
            .unwrap_or(project.header.friction_method)
        {
            FrictionMethod::HazenWilliams => {}
            FrictionMethod::DarcyWeisbach => {
                let density = project.header.fluid_density.kg_m3();
                let viscosity = project.header.fluid_viscosity.m2_s();
                if !(density.is_finite()
                    && density > 0.0
                    && viscosity.is_finite()
                    && viscosity > 0.0)
                {
                    return Err(CalcError::InvalidNetwork(
                        "Darcy–Weisbach needs a fluid density and a kinematic viscosity > 0 \
                         (project data)"
                            .to_string(),
                    ));
                }
                let roughness_m = project.header.effective_default_roughness().m();
                if !(roughness_m.is_finite() && roughness_m > 0.0) {
                    return Err(CalcError::InvalidNetwork(
                        "Darcy–Weisbach needs a pipe roughness > 0 (project data)".to_string(),
                    ));
                }
                darcy = Some((
                    Fluid {
                        density_kg_m3: density,
                        kinematic_viscosity_m2_s: viscosity,
                    },
                    roughness_m,
                ));
            }
            FrictionMethod::PowerLaw => {
                let premix = project
                    .header
                    .foam
                    .as_ref()
                    .and_then(|foam| foam.premix.as_ref())
                    .ok_or_else(|| {
                        CalcError::InvalidNetwork(
                            "Power-law calculation needs a premix fluid (Schaummittel); \
                             select one in the design basis or run SPRI_FOAM (project data)"
                                .to_string(),
                        )
                    })?;
                let n = premix.flow_index_n;
                let k = premix.consistency_pa_s_n;
                let density = premix.density_kg_m3;
                if !(n.is_finite() && n > 0.0 && k.is_finite() && k > 0.0)
                    || !(density.is_finite() && density > 0.0)
                {
                    return Err(CalcError::InvalidNetwork(
                        "Power-law calculation needs n > 0, K > 0 and a premix density > 0 \
                         (project data)"
                            .to_string(),
                    ));
                }
                power_law = Some((n, k, density));
            }
        }
        Ok(Self {
            form: hw_form(opts),
            darcy,
            power_law,
        })
    }

    /// The link law for a pipe with C-factor `c` and optional roughness override.
    pub(crate) fn model(
        &self,
        c: f64,
        roughness: Option<spri_model::units::Length>,
    ) -> FrictionModel {
        if let Some((flow_index, consistency_pa_s_n, density_kg_m3)) = self.power_law {
            return FrictionModel::PowerLaw {
                flow_index,
                consistency_pa_s_n,
                density_kg_m3,
            };
        }
        match self.darcy {
            None => FrictionModel::HazenWilliams { c, form: self.form },
            Some((fluid, default_roughness_m)) => FrictionModel::DarcyColebrook {
                roughness_m: roughness
                    .map(|value| value.m())
                    .filter(|value| value.is_finite() && *value > 0.0)
                    .unwrap_or(default_roughness_m),
                fluid,
            },
        }
    }
}

/// Fitting equivalent-length correction `k_C = (C/120)^1.85`. It
/// only applies to Hazen–Williams; the correction is 1.0 under Darcy–Weisbach.
fn equivalent_length_factor(project: &Project, opts: &CalcOptions, c: f64) -> f64 {
    let method = opts
        .friction_method
        .unwrap_or(project.header.friction_method);
    if opts.apply_c_correction && method == FrictionMethod::HazenWilliams {
        laws::equivalent_length_c_factor(c)
    } else {
        1.0
    }
}

/// The per-pipe C-factor: the pipe's override, else the project default
/// (`ProjectHeader::c_value_default`, default 120.0).
///
/// One source for the solver, the CSV `C` column (`calc/export.rs`) and the
/// pipe dialog: pipe override → `CalcOptions::c_value_default` (the run
/// snapshot) → project header → 120.
pub fn pipe_c_factor(project: &Project, opts: &CalcOptions, pipe: &Pipe) -> f64 {
    match pipe.c_factor {
        Some(c) if c > 0.0 => c,
        _ => project_default_c(project, opts),
    }
}

/// The project-wide Hazen–Williams C default (default 120).
pub(crate) fn project_default_c(project: &Project, opts: &CalcOptions) -> f64 {
    opts.c_value_default
        .filter(|c| c.is_finite() && *c > 0.0)
        .unwrap_or({
            if project.header.c_value_default > 0.0 {
                project.header.c_value_default
            } else {
                120.0
            }
        })
}

/// Pipe standard that resolves a pipe's series: the settings/run standard,
/// else the project header mirror.
pub(crate) fn pipe_standard<'a>(project: &'a Project, opts: &'a CalcOptions) -> &'a str {
    opts.standard.as_deref().unwrap_or(&project.header.standard)
}

/// Inner diameter in metres for `pipe`: the model's value wins, the selected
/// pipe-size variant's row is next, then the stored tables by nominal DN
/// (column `U_`). A selected series without a row
/// for the DN is an error — never another series' diameter.
fn pipe_inner_diameter_m(
    project: &Project,
    tables: &ProjectTables,
    opts: &CalcOptions,
    pipe: &Pipe,
) -> Result<f64, CalcError> {
    resolved_inner_diameter_m(project, tables, opts, pipe).ok_or_else(|| {
        CalcError::InnerDiameterMissing {
            problems: vec![missing_series_row(
                pipe_standard(project, opts),
                tables,
                pipe,
            )],
        }
    })
}

/// The one inner-diameter resolution: `Some(m)` for the model value or a
/// tables row, `None` when the selected series has no row for the DN.
fn resolved_inner_diameter_m(
    project: &Project,
    tables: &ProjectTables,
    opts: &CalcOptions,
    pipe: &Pipe,
) -> Option<f64> {
    resolved_inner_diameter_m_for(pipe_standard(project, opts), tables, pipe)
}

/// [`resolved_inner_diameter_m`] against an explicit pipe standard (the
/// plugin passes the one from its project settings, not the header mirror).
///
/// # Precedence
///
/// 1. An element-stored diameter ([`Pipe::inner_diameter_override`]) wins: a
///    file that really stores a per-pipe value, or a user entry, states the
///    pipe's hydraulic diameter, and the calculation must use it, not the
///    table (the same rule as for element-stored equivalent lengths).
/// 2. An explicit pipe-size variant ([`Pipe::material`]) resolves the diameter
///    from that series' row; a missing DN is an error for that series (never
///    another series' diameter).
/// 3. Otherwise the project's stored table is
///    authoritative (column `U_`). Imported pipes carry no series and
///    no stored diameter, so their hydraulic
///    diameter comes from the project table. The fill-in cache
///    [`Pipe::inner_diameter`] never decides.
fn resolved_inner_diameter_m_for(
    standard: &str,
    tables: &ProjectTables,
    pipe: &Pipe,
) -> Option<f64> {
    if let Some(stored) = pipe.inner_diameter_override.filter(|d| d.m() > 0.0) {
        return Some(stored.m());
    }
    if let Some(variant) = pipe_variant_for(standard, tables, pipe) {
        // The selected pipe-size variant carries its own inner diameter
        // (EN 10255 medium vs EN 10217/10220 thin-wall, Sch 40 vs Sch 10).
        return variant
            .inner_diameter_mm(pipe.nominal_dn)
            .map(|mm| mm / 1000.0);
    }
    tables
        .inner_diameter(pipe.nominal_dn)
        .map(|diameter| diameter.m())
}

/// The one inner diameter in **millimetres** for `pipe`, for callers outside
/// the solver that must show the same value the calculation used: the
/// element-stored override is first, then the selected
/// pipe-size variant's row, then the tables (the project's AEQUIVAL table).
/// `None` when the selected series has no row for the DN — callers show no
/// value, never a fallback.
///
/// `standard` is the plugin's settings standard (the same one the gather step
/// passes to [`missing_inner_diameter_rows_for`]); `tables` is the tables
/// the calculation uses.
pub fn pipe_inner_diameter_mm(standard: &str, tables: &ProjectTables, pipe: &Pipe) -> Option<f64> {
    resolved_inner_diameter_m_for(standard, tables, pipe).map(|metres| metres * 1000.0)
}

/// One clear description of `pipe`'s missing series row: the stored series,
/// the affected pipe number and a series of the same standard that has the DN.
fn missing_series_row(standard: &str, tables: &ProjectTables, pipe: &Pipe) -> MissingSeriesRow {
    let stored = pipe.material.as_deref().unwrap_or("").trim();
    let series = match pipe_variant_for(standard, tables, pipe) {
        Some(variant) => variant.series_name().to_string(),
        None if stored.is_empty() => "the built-in table".to_string(),
        None => stored.to_string(),
    };
    let suggestion = tables
        .variant_with_dn(standard, pipe.nominal_dn)
        .map(|variant| variant.series_name().to_string())
        .unwrap_or_else(|| "another pipe standard".to_string());
    MissingSeriesRow {
        dn: pipe.nominal_dn,
        series,
        pipes: if pipe.number.trim().is_empty() {
            Vec::new()
        } else {
            vec![pipe.number.clone()]
        },
        suggestion,
    }
}

/// One [`MissingSeriesRow`] per affected series/DN, with every pipe number of
/// that group (run by [`crate::build_hyd_network`] and by the plugin before its
/// topology check, so the user sees one error per choice, not one per pipe).
pub fn missing_inner_diameter_rows(
    project: &Project,
    tables: &ProjectTables,
) -> Vec<MissingSeriesRow> {
    missing_inner_diameter_rows_for(project, &project.header.standard, tables)
}

/// [`missing_inner_diameter_rows`] against an explicit pipe standard (the
/// plugin's settings standard; the header is only its dialog mirror).
pub fn missing_inner_diameter_rows_for(
    project: &Project,
    standard: &str,
    tables: &ProjectTables,
) -> Vec<MissingSeriesRow> {
    let mut groups: BTreeMap<(String, i32), MissingSeriesRow> = BTreeMap::new();
    for pipe in project.network.pipes.values() {
        // Ideal connectors carry no hydraulic link and no diameter lookup.
        if is_ideal_connector(pipe) {
            continue;
        }
        if resolved_inner_diameter_m_for(standard, tables, pipe).is_some() {
            continue;
        }
        let row = missing_series_row(standard, tables, pipe);
        let key = (row.series.clone(), row.dn);
        if let Some(existing) = groups.get_mut(&key) {
            for number in row.pipes {
                if !existing.pipes.contains(&number) {
                    existing.pipes.push(number);
                }
            }
        } else {
            groups.insert(key, row);
        }
    }
    groups.into_values().collect()
}

/// The pipe-size variant stored on `pipe` (`Pipe::material`/stamp `series`),
/// resolved against the run/settings pipe standard.
///
/// # Precedence
///
/// A pipe that carries an **explicit** size variant (`Pipe::material`) is
/// priced from that variant's own table: the user chose the series, and its
/// inner diameter and fitting lengths must stay that series' values.
///
/// A pipe **without** a series is priced from the calculation's tables — the
/// project's AEQUIVAL table (`conversionTableID`). The import
/// deliberately attaches no series to legacy pipes, so every fitting of an
/// imported project is priced from the project table (`W` from its `W_`
/// column) instead of an imported built-in default.
fn pipe_variant<'a>(
    project: &'a Project,
    opts: &CalcOptions,
    tables: &'a ProjectTables,
    pipe: &Pipe,
) -> Option<&'a PipeVariantSnapshot> {
    pipe_variant_for(pipe_standard(project, opts), tables, pipe)
}

/// [`pipe_variant`] against an explicit pipe standard (settings vs header).
fn pipe_variant_for<'a>(
    _standard: &str,
    tables: &'a ProjectTables,
    pipe: &Pipe,
) -> Option<&'a PipeVariantSnapshot> {
    let id = pipe
        .material
        .as_deref()
        .filter(|value| !value.trim().is_empty() && !value.eq_ignore_ascii_case("DIN"))?;
    // The series id is unique across the standards (sch40/sch10/en10255/…);
    // the catalog lookup also matches by id, not by the project label.
    tables.pipe_variant(id)
}

/// The model node on the other side of `pipe` from `node`.
fn other_end(pipe: &Pipe, node: NodeId) -> Option<NodeId> {
    if pipe.from == node {
        Some(pipe.to)
    } else if pipe.to == node {
        Some(pipe.from)
    } else {
        None
    }
}

/// How a valve is represented in the solver network.
#[derive(Debug, Clone)]
pub(crate) enum ValvePlacement {
    /// Inline valve on a degree-2 node: its equivalent length rides on
    /// `loss_pipe` (the smaller-DN of the two incident pipes, ties by id).
    Inline {
        /// Pipe carrying the valve's equivalent length.
        loss_pipe: PipeId,
    },
    /// The valve has its own `from`/`to` link.
    OwnLink {
        /// Start node of the valve link.
        from: NodeId,
        /// End node of the valve link.
        to: NodeId,
        /// Equivalent length in metres (already `k_C`-corrected).
        loss_m: f64,
        /// Inner diameter used for the Hazen–Williams loss, in metres.
        diameter_m: f64,
        /// Hazen–Williams C used for the loss.
        c: f64,
    },
    /// Inline check valve: the downstream pipe is detached to a virtual node
    /// and a one-way [`LinkLaw::CheckValve`] links the upstream side to it.
    InlineCheck {
        /// The valve's model node (whose solver index is the upstream side).
        node: NodeId,
        /// Pipe carrying the valve's equivalent length.
        loss_pipe: PipeId,
        /// The pipe away from the supply side (detached to a virtual node).
        downstream_pipe: PipeId,
    },
}

/// One planned valve placement.
#[derive(Debug, Clone)]
pub(crate) struct ValvePlan {
    /// Stable valve id (for [`IdMap::valve_pipes`]/[`IdMap::valve_links`]).
    pub(crate) valve: ValveId,
    /// Presentation number (for error messages).
    pub(crate) number: String,
    /// Valve kind.
    pub(crate) kind: ValveKind,
    /// Where/how it is placed.
    pub(crate) placement: ValvePlacement,
}

/// Pipe a **single-node** inline valve is priced on. The rule lives in
/// [`spri_model::network::inline_valve_loss_pipe`], the lowest shared crate,
/// so the solver, the report and the DAT exporter read one definition.
pub use spri_model::network::inline_valve_loss_pipe;

/// Plans every valve before the union-find pass.
///
/// Returns the extra equivalent length (metres, already `k_C`-corrected) that
/// belongs on each model pipe and the own-link/split placements. Any valve that
/// is neither on its own link nor inline on a degree-2, emitter-free node is a
/// [`CalcError::ValveNotInline`] — never silently skipped.
pub(crate) fn plan_valves(
    project: &Project,
    tables: &ProjectTables,
    opts: &CalcOptions,
) -> Result<(BTreeMap<PipeId, f64>, Vec<ValvePlan>), CalcError> {
    let network = &project.network;
    if network.valves.is_empty() {
        return Ok((BTreeMap::new(), Vec::new()));
    }

    // Incident pipes per node (deterministic: `pipes` is a BTreeMap).
    let mut incident: BTreeMap<NodeId, Vec<&Pipe>> = BTreeMap::new();
    for pipe in network.pipes.values() {
        incident.entry(pipe.from).or_default().push(pipe);
        if pipe.to != pipe.from {
            incident.entry(pipe.to).or_default().push(pipe);
        }
    }
    let emitter_nodes: std::collections::BTreeSet<NodeId> = network
        .emitters
        .values()
        .map(|emitter| emitter.node)
        .collect();
    let supply_nodes: std::collections::BTreeSet<NodeId> = network
        .supplies
        .values()
        .map(|supply| supply.node)
        .collect();

    // Pipes that already carry loss: the deterministic choice for a link's
    // diameter (an ideal zero-length stub has no DN in practice).
    let first_incident = |node: NodeId| -> Option<&Pipe> {
        incident.get(&node).and_then(|pipes| {
            pipes
                .iter()
                .copied()
                .find(|pipe| !is_ideal_connector(pipe))
                .or_else(|| pipes.first().copied())
        })
    };

    let mut extra: BTreeMap<PipeId, f64> = BTreeMap::new();
    let mut plans = Vec::new();
    for valve in network.valves.values() {
        let not_inline = |reason: &str| CalcError::ValveNotInline {
            valve: valve.number.clone(),
            reason: reason.to_string(),
        };

        // --- own link: both endpoints set and different -----------------------
        let own_link = match (valve.from, valve.to) {
            (Some(from), Some(to)) if from != to => Some((from, to)),
            _ => None,
        };

        if let Some((from, to)) = own_link {
            if !network.nodes.contains_key(&from) || !network.nodes.contains_key(&to) {
                return Err(not_inline("its from/to node is not in the network"));
            }
            let adjacent = first_incident(from)
                .or_else(|| first_incident(to))
                .ok_or_else(|| not_inline("no adjacent pipe to take the DN from"))?;
            let (loss_m, diameter_m, c) = valve_loss(project, tables, opts, valve, adjacent)
                .map_err(|_| {
                    not_inline("its DN has no valve column in the equivalent-length table")
                })?;
            if valve.kind == ValveKind::Check {
                // A check valve whose ends are already joined by pipes sits in
                // a loop — its direction would be a guess.
                if path_exists(network, from, to, None) {
                    return Err(CalcError::CheckValveInLoop {
                        valve: valve.number.clone(),
                    });
                }
            }
            plans.push(ValvePlan {
                valve: valve.id,
                number: valve.number.clone(),
                kind: valve.kind,
                placement: ValvePlacement::OwnLink {
                    from,
                    to,
                    loss_m,
                    diameter_m,
                    c,
                },
            });
            continue;
        }

        // --- single node: inline on exactly two pipes -------------------------
        let node = match (valve.from, valve.to) {
            (Some(from), Some(to)) if from == to => from,
            (Some(node), None) | (None, Some(node)) => node,
            (None, None) => return Err(not_inline("neither from nor to is set")),
            // Two different nodes were handled as an own link above.
            _ => unreachable!("own-link case returned above"),
        };
        if !network.nodes.contains_key(&node) {
            return Err(not_inline("its node is not in the network"));
        }
        if emitter_nodes.contains(&node) {
            return Err(not_inline("an emitter sits on its node"));
        }
        let pipes = incident.get(&node).cloned().unwrap_or_default();
        // A self-loop pipe counts once (its two ends are the same node).
        let unique: BTreeMap<PipeId, &Pipe> = pipes.iter().map(|pipe| (pipe.id, *pipe)).collect();
        if unique.len() != 2 {
            return Err(not_inline(&format!(
                "it sits on {} pipe(s), not exactly 2 (degree 2 required)",
                unique.len()
            )));
        }
        // VdS G.1.4.3 / NFPA 13 28.2.4.8.1(6): a reducing fitting is priced at
        // the smaller diameter (DN tie → id). The one rule is
        // `inline_valve_loss_pipe`, shared with the report.
        let loss_id = inline_valve_loss_pipe(network, valve)
            .ok_or_else(|| not_inline("no loss pipe for the inline valve"))?;
        let two: Vec<&Pipe> = unique.into_values().collect();
        let (first, second) = if two[0].id == loss_id {
            (two[0], two[1])
        } else {
            (two[1], two[0])
        };
        let loss_pipe = first;
        let (loss_m, _diameter_m, _c) = valve_loss(project, tables, opts, valve, loss_pipe)
            .map_err(|_| not_inline("its DN has no valve column in the equivalent-length table"))?;
        *extra.entry(loss_pipe.id).or_insert(0.0) += loss_m;

        if valve.kind == ValveKind::Check {
            let upstream_pipe = inline_check_upstream(network, node, first, second, &supply_nodes)
                .map_err(|reason| match reason {
                    DirectionError::Loop => CalcError::CheckValveInLoop {
                        valve: valve.number.clone(),
                    },
                    DirectionError::Ambiguous => CalcError::CheckValveDirection {
                        valve: valve.number.clone(),
                    },
                })?;
            let downstream_pipe = if upstream_pipe == first.id {
                second.id
            } else {
                first.id
            };
            // The split needs a real link on the downstream side. If the
            // non-loss pipe is an ideal connector it has no solver link to
            // move; reject rather than silently dropping the one-way element.
            let downstream = &network.pipes[&downstream_pipe];
            if downstream_pipe != loss_pipe.id && is_ideal_connector(downstream) {
                return Err(not_inline(
                    "the downstream pipe is a zero-length ideal connector (cannot split it)",
                ));
            }
            plans.push(ValvePlan {
                valve: valve.id,
                number: valve.number.clone(),
                kind: valve.kind,
                placement: ValvePlacement::InlineCheck {
                    node,
                    loss_pipe: loss_pipe.id,
                    downstream_pipe,
                },
            });
        } else {
            plans.push(ValvePlan {
                valve: valve.id,
                number: valve.number.clone(),
                kind: valve.kind,
                placement: ValvePlacement::Inline {
                    loss_pipe: loss_pipe.id,
                },
            });
        }
    }

    Ok((extra, plans))
}

/// One planned pump placement.
#[derive(Debug, Clone)]
pub(crate) struct PumpPlan {
    /// Stable pump id (for [`IdMap::pump_links`]).
    pub(crate) pump: PumpId,
    /// Presentation number for error messages.
    pub(crate) number: String,
    /// Model node the pump sits on (the upstream/supply side).
    pub(crate) node: NodeId,
    /// Pipe on the suction side (used for the suction-velocity warning).
    pub(crate) upstream_pipe: PipeId,
    /// Pipe detached to the virtual downstream node.
    pub(crate) downstream_pipe: PipeId,
    /// Speed-scaled characteristic curve (l/min, bar).
    pub(crate) curve: PumpCurve,
}

/// Plans every placed pump before the topology is built.
///
/// A pump must sit on a degree-2, emitter-free node between two real pipes.
/// Its direction is **away from the supply**, exactly like an inline check
/// valve ([`inline_check_upstream`]): the upstream pipe is on the supply side,
/// the downstream pipe is detached to a virtual node and the `Pump` link feeds
/// that node. This makes a reversed pipe orientation harmless.
pub(crate) fn plan_pumps(
    project: &Project,
    opts: &CalcOptions,
) -> Result<Vec<PumpPlan>, CalcError> {
    let network = &project.network;
    if network.pumps.values().all(|pump| pump.node.is_none()) {
        return Ok(Vec::new());
    }

    let mut incident: BTreeMap<NodeId, Vec<&Pipe>> = BTreeMap::new();
    for pipe in network.pipes.values() {
        incident.entry(pipe.from).or_default().push(pipe);
        if pipe.to != pipe.from {
            incident.entry(pipe.to).or_default().push(pipe);
        }
    }
    let emitter_nodes: std::collections::BTreeSet<NodeId> = network
        .emitters
        .values()
        .map(|emitter| emitter.node)
        .collect();
    let supply_nodes: std::collections::BTreeSet<NodeId> = network
        .supplies
        .values()
        .map(|supply| supply.node)
        .collect();
    let k_s = opts
        .profile
        .static_head_bar_per_m(project.header.fluid_density.kg_m3());

    let mut plans = Vec::new();
    for pump in network.pumps.values().filter(|pump| pump.node.is_some()) {
        // Invariant: the filter above keeps only pumps with a node.
        let node = pump.node.expect("placed pump has a node");
        if !network.nodes.contains_key(&node) {
            return Err(CalcError::InvalidNetwork(format!(
                "pump '{}' references a missing node",
                pump.number
            )));
        }
        if emitter_nodes.contains(&node) {
            return Err(CalcError::InvalidNetwork(format!(
                "pump '{}' shares its node with an emitter (pump-not-inline)",
                pump.number
            )));
        }
        let pipes = incident.get(&node).cloned().unwrap_or_default();
        let unique: BTreeMap<PipeId, &Pipe> = pipes.iter().map(|pipe| (pipe.id, *pipe)).collect();

        // A pump placed on the supply node itself sits between the feed-in
        // point and the one pipe leaving it (the common "pump at the
        // Einspeisepunkt" arrangement). The fixed head / supply-curve node stays
        // the upstream node and the pipe is detached to the pump's virtual
        // downstream node, so the pump head is added to the supply pressure
        // (a supply feeds through a pump).
        if supply_nodes.contains(&node) {
            if unique.len() != 1 {
                return Err(CalcError::InvalidNetwork(format!(
                    "pump '{}' sits on the supply node with {} pipe(s); exactly 1 is \
                     required to tell which side it feeds (pump-not-inline)",
                    pump.number,
                    unique.len()
                )));
            }
            // Invariant: the length check above guarantees one entry.
            let pipe = *unique.values().next().expect("one incident pipe");
            if is_ideal_connector(pipe) {
                return Err(CalcError::InvalidNetwork(format!(
                    "pump '{}': the pipe after the supply node is a zero-length ideal \
                     connector (pump-not-inline)",
                    pump.number
                )));
            }
            let curve = pump_curve_bar(pump, k_s).map_err(CalcError::Solver)?;
            plans.push(PumpPlan {
                pump: pump.id,
                number: pump.number.clone(),
                node,
                upstream_pipe: pipe.id,
                downstream_pipe: pipe.id,
                curve,
            });
            continue;
        }

        if unique.len() != 2 {
            return Err(CalcError::InvalidNetwork(format!(
                "pump '{}' sits on {} pipe(s), not exactly 2 (pump-not-inline)",
                pump.number,
                unique.len()
            )));
        }
        let mut two: Vec<&Pipe> = unique.into_values().collect();
        two.sort_by_key(|pipe| pipe.id);
        let (first, second) = (two[0], two[1]);
        let upstream_pipe = inline_check_upstream(network, node, first, second, &supply_nodes)
            .map_err(|_| {
                CalcError::InvalidNetwork(format!(
                    "pump '{}': the direction away from the supply is ambiguous \
                     (pump-not-inline)",
                    pump.number
                ))
            })?;
        let downstream_pipe = if upstream_pipe == first.id {
            second.id
        } else {
            first.id
        };
        if is_ideal_connector(&network.pipes[&downstream_pipe]) {
            return Err(CalcError::InvalidNetwork(format!(
                "pump '{}': the downstream pipe is a zero-length ideal connector \
                 (pump-not-inline)",
                pump.number
            )));
        }
        let curve = pump_curve_bar(pump, k_s).map_err(CalcError::Solver)?;
        plans.push(PumpPlan {
            pump: pump.id,
            number: pump.number.clone(),
            node,
            upstream_pipe,
            downstream_pipe,
            curve,
        });
    }
    Ok(plans)
}

/// Speed-scaled pump curve in the solver's units `(Q l/min, H bar)`.
///
/// Affinity laws: `Q ∝ n`, `H ∝ n²` (pump speed scaling).
/// `k_s` converts the model's head in metres of water to bar.
fn pump_curve_bar(pump: &Pump, k_s: f64) -> Result<PumpCurve, spri_hydraulics::HydError> {
    let speed = pump.speed;
    let points = pump
        .curve
        .iter()
        .map(|point| {
            (
                point.flow.m3_s() * 60_000.0 * speed,
                point.head_m.m() * k_s * speed * speed,
            )
        })
        .collect();
    PumpCurve::new(points)
}

/// Equivalent length (metres, `k_C`-corrected), inner diameter (m) and C for a
/// valve priced from `pipe`'s DN.
///
/// A "Ventil" (globe or any alarm valve: wet/dry/deluge) is priced with the
/// project **system** column in [`CalcOptions::valve_kind`] (`N_`/`R_`/`P_`);
/// the valve object's own kind only selects the fitting
/// counter. Gate stays `S_`, check/butterfly stay `K_`.
fn valve_loss(
    project: &Project,
    tables: &ProjectTables,
    opts: &CalcOptions,
    valve: &Valve,
    pipe: &Pipe,
) -> Result<(f64, f64, f64), CalcError> {
    // A manual equivalent length (`AequiLaenge`) wins unless the "from table"
    // toggle is on (`AequiAuto`).
    let product = valve
        .catalog_ref
        .as_deref()
        .map(str::trim)
        .filter(|key| !key.is_empty());
    let equivalent_m = if let (true, Some(product)) = (valve.use_table, product) {
        // One manufacturer's valve chosen for this element: its published
        // length at the pipe's size (C = 120 basis), never another product's.
        spri_catalog::open_valves::open_valve_product(product, pipe.nominal_dn)
            .ok_or_else(|| CalcError::ValveNotInline {
                valve: valve.number.clone(),
                reason: format!("{product} is not published in DN {}", pipe.nominal_dn),
            })?
            .as_c120()
    } else if valve.use_table {
        // The `Ventil` counter is priced by the project's Anlagenart,
        // never by the valve object's kind. A hydrant
        // system has no column at all, so its `Ventil` counts add 0 m.
        let priced_kind = match valve.kind {
            ValveKind::Gate | ValveKind::Check | ValveKind::Butterfly => valve.kind,
            ValveKind::Globe
            | ValveKind::WetAlarm
            | ValveKind::DryAlarm
            | ValveKind::Deluge
            | ValveKind::NoColumn => opts.valve_kind,
        };
        if priced_kind == ValveKind::NoColumn {
            0.0
        } else {
            let from_variant = pipe_variant(project, opts, tables, pipe)
                .map(|variant| variant.alarm_valve(pipe.nominal_dn, priced_kind));
            match from_variant {
                Some(Some(length)) => length.m(),
                Some(None) => {
                    return Err(CalcError::ValveNotInline {
                        valve: valve.number.clone(),
                        reason: format!(
                            "DN {} has no valve column in the selected pipe series",
                            pipe.nominal_dn
                        ),
                    })
                }
                None => tables
                    .alarm_valve(pipe.nominal_dn, priced_kind)
                    .ok_or_else(|| CalcError::ValveNotInline {
                        valve: valve.number.clone(),
                        reason: format!("DN {} has no valve column", pipe.nominal_dn),
                    })?
                    .m(),
            }
        }
    } else {
        valve
            .equivalent_length_m
            .ok_or_else(|| CalcError::ValveNotInline {
                valve: valve.number.clone(),
                reason: "a manual equivalent length is required when \"from table\" is off".into(),
            })?
            .m()
    };
    let c = pipe_c_factor(project, opts, pipe);
    let k_c = equivalent_length_factor(project, opts, c);
    let diameter_m = pipe_inner_diameter_m(project, tables, opts, pipe)?;
    Ok((equivalent_m * k_c, diameter_m, c))
}

/// Whether `start` and `target` are connected through pipes, optionally
/// avoiding `blocked` (used for loop detection and inline direction).
fn path_exists(network: &Network, start: NodeId, target: NodeId, blocked: Option<NodeId>) -> bool {
    if start == target {
        return true;
    }
    let neighbours = adjacency(network);
    let mut seen = std::collections::BTreeSet::new();
    let mut stack = vec![start];
    seen.insert(start);
    while let Some(node) = stack.pop() {
        if node == target {
            return true;
        }
        if blocked == Some(node) {
            continue;
        }
        for &next in neighbours.get(&node).map(Vec::as_slice).unwrap_or_default() {
            if blocked == Some(next) {
                continue;
            }
            if seen.insert(next) {
                stack.push(next);
            }
        }
    }
    false
}

/// Node → neighbouring nodes through pipes (built per query: O(E)).
fn adjacency(network: &Network) -> BTreeMap<NodeId, Vec<NodeId>> {
    let mut neighbours: BTreeMap<NodeId, Vec<NodeId>> = BTreeMap::new();
    for pipe in network.pipes.values() {
        neighbours.entry(pipe.from).or_default().push(pipe.to);
        if pipe.to != pipe.from {
            neighbours.entry(pipe.to).or_default().push(pipe.from);
        }
    }
    neighbours
}

/// Whether the component reachable from `start` (avoiding `blocked`) contains
/// a supply node.
fn side_has_supply(
    network: &Network,
    start: NodeId,
    blocked: &std::collections::BTreeSet<NodeId>,
    supply_nodes: &std::collections::BTreeSet<NodeId>,
) -> bool {
    let neighbours = adjacency(network);
    let mut seen = std::collections::BTreeSet::new();
    let mut stack = vec![start];
    seen.insert(start);
    while let Some(node) = stack.pop() {
        if supply_nodes.contains(&node) {
            return true;
        }
        if blocked.contains(&node) {
            continue;
        }
        for &next in neighbours.get(&node).map(Vec::as_slice).unwrap_or_default() {
            if blocked.contains(&next) {
                continue;
            }
            if seen.insert(next) {
                stack.push(next);
            }
        }
    }
    false
}

/// Why an inline element's direction cannot be decided.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DirectionError {
    /// Its two sides are still connected through other pipes.
    Loop,
    /// Both sides (or neither) lead to a water supply and no rule tells them apart.
    Ambiguous,
}

/// Direction of an inline check valve (or pump): the upstream pipe is the one whose
/// other endpoint is on the supply side of `node`.
///
/// When both sides lead to a supply (two tank + pump trains feeding one network), two
/// tie-breaks follow: the side whose supply is reached without passing another pump (a valve
/// between a pump and its own tank), then the side without sprinklers or hydrants (a
/// discharge check valve: its pump train feeds the system on the other side; a real drawing
/// was refused with "check-valve-in-loop" there, Dec 2026).
fn inline_check_upstream(
    network: &Network,
    node: NodeId,
    first: &Pipe,
    second: &Pipe,
    supply_nodes: &std::collections::BTreeSet<NodeId>,
) -> Result<PipeId, DirectionError> {
    let first_other = other_end(first, node).ok_or(DirectionError::Ambiguous)?;
    let second_other = other_end(second, node).ok_or(DirectionError::Ambiguous)?;
    if path_exists(network, first_other, second_other, Some(node)) {
        return Err(DirectionError::Loop);
    }
    let blocked = std::collections::BTreeSet::from([node]);
    let first_has_supply = side_has_supply(network, first_other, &blocked, supply_nodes);
    let second_has_supply = side_has_supply(network, second_other, &blocked, supply_nodes);
    match (first_has_supply, second_has_supply) {
        (true, false) => Ok(first.id),
        (false, true) => Ok(second.id),
        (true, true) => {
            // Parallel trains (supply + pump twice, joined downstream): each element's own
            // supply is the one reached without passing another pump (two tanks, two pumps,
            // one network).
            let mut pumps_blocked = blocked.clone();
            pumps_blocked.extend(
                network
                    .pumps
                    .values()
                    .filter_map(|pump| pump.node)
                    .filter(|pump_node| *pump_node != node),
            );
            match (
                side_has_supply(network, first_other, &pumps_blocked, supply_nodes),
                side_has_supply(network, second_other, &pumps_blocked, supply_nodes),
            ) {
                (true, false) => return Ok(first.id),
                (false, true) => return Ok(second.id),
                _ => {}
            }
            // Water flows from a supply train to the sprinklers: the side without any
            // outlet is the upstream one.
            let outlets: std::collections::BTreeSet<NodeId> = network
                .emitters
                .values()
                .map(|emitter| emitter.node)
                .collect();
            match (
                side_has_supply(network, first_other, &blocked, &outlets),
                side_has_supply(network, second_other, &blocked, &outlets),
            ) {
                (false, true) => Ok(first.id),
                (true, false) => Ok(second.id),
                _ => Err(DirectionError::Ambiguous),
            }
        }
        (false, false) => Err(DirectionError::Ambiguous),
    }
}

/// Equivalent length (m) of one fitting count on a pipe, priced from the
/// tables by the pipe's DN.
fn fitting_equivalent_m(
    project: &Project,
    tables: &ProjectTables,
    opts: &CalcOptions,
    pipe: &Pipe,
    kind: FittingKind,
    count: u32,
) -> Result<f64, CalcError> {
    let dn = pipe.nominal_dn;
    let variant = pipe_variant(project, opts, tables, pipe);
    // A hydrant system prices every `Ventil` count at 0 m.
    if kind == FittingKind::Ventil && opts.valve_kind == ValveKind::NoColumn {
        return Ok(0.0);
    }
    // No equivalent-length column exists for these kinds in any table,
    // variant or project copy: they add no length. Checked
    // before the variant lookup, which would otherwise report a missing row
    // for a kind the row simply does not carry.
    if matches!(kind, FittingKind::Sonstiges | FittingKind::Other(_)) {
        return Ok(0.0);
    }
    // A selected pipe-size variant brings its own equivalent-length table
    // (NFPA Table 28.2.3.1.1 incl. the 45° column, EN 10255/10217, Sch 10).
    if let Some(variant) = variant {
        let metres = if kind == FittingKind::Ventil {
            variant.alarm_valve(dn, opts.valve_kind)
        } else {
            variant.equivalent_length(dn, kind).or_else(|| {
                // No 45° value in the source: price it as the variant's own
                // full bend, never another table.
                (kind == FittingKind::Bogen45)
                    .then(|| variant.equivalent_length(dn, FittingKind::Bogen))
                    .flatten()
            })
        };
        return metres
            .map(|metres| metres.m() * f64::from(count))
            .ok_or_else(|| CalcError::EquivalentLengthMissing {
                dn,
                context: pipe.number.clone(),
            });
    }
    let metres = match kind {
        // Priced by system type: column N_/R_/P_.
        FittingKind::Ventil => tables.alarm_valve(dn, opts.valve_kind).ok_or_else(|| {
            CalcError::EquivalentLengthMissing {
                dn,
                context: pipe.number.clone(),
            }
        })?,
        // No AEQUIVAL column exists for these kinds (see the table docs);
        // they add no equivalent length, as in the calculation's own key set.
        // (Handled before the variant lookup above.)
        // Some tables carry no 45° column: price it
        // as the full bend there; NFPA/EN variants use their own 45° value.
        FittingKind::Bogen45 => tables
            .equivalent_length(dn, FittingKind::Bogen)
            .ok_or_else(|| CalcError::EquivalentLengthMissing {
                dn,
                context: pipe.number.clone(),
            })?,
        // The five fitting columns T_/B_/W_/S_/K_.
        other => tables.equivalent_length(dn, other).ok_or_else(|| {
            CalcError::EquivalentLengthMissing {
                dn,
                context: pipe.number.clone(),
            }
        })?,
    };
    Ok(metres.m() * f64::from(count))
}

/// Hydraulic length of one pipe exactly as the solver uses it.
///
/// One source for the report HTML/CSV, the PDF/results-window tables and the
/// pipe dialog: [`length_m`](Self::length_m) is the geometric length and
/// [`equivalent_m`](Self::equivalent_m) the total equivalent length
/// (Sonderlänge + reducer + custom + tables fittings + planned inline valve,
/// `k_C`-corrected).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PipeHydraulicLength {
    /// Geometric pipe length in metres (without fittings).
    pub length_m: f64,
    /// Equivalent length of all fittings, Sonderlänge and the planned inline
    /// valve in metres, after the solver's `k_C = (C/120)^1.85` correction.
    pub equivalent_m: f64,
}

impl PipeHydraulicLength {
    /// Total hydraulic length `length_m + equivalent_m` in metres.
    pub fn hydraulic_m(&self) -> f64 {
        self.length_m + self.equivalent_m
    }
}

/// Equivalent length of all fittings on `pipe` exactly as the solver prices
/// them, plus the hydraulic total length.
///
/// Includes the pipe's Sonderlänge, derived/manual/reducer/custom fittings,
/// the valve column per [`CalcOptions::valve_kind`], the planned inline valve
/// on this pipe ([`inline_valve_loss_pipe`]), a selected
/// pipe-size variant (Sch 10/NFPA table, …) and the `k_C=(C/120)^1.85`
/// correction when [`CalcOptions::apply_c_correction`] is on. The engine's
/// link pricing calls the same function, so the renderers cannot
/// drift from the calculation.
///
/// # Errors
/// [`CalcError::EquivalentLengthMissing`] when a fitting has no price for the
/// pipe's DN; [`CalcError::ValveNotInline`] when a valve cannot be planned.
pub fn pipe_hydraulic_length(
    project: &Project,
    tables: &ProjectTables,
    opts: &CalcOptions,
    pipe: &Pipe,
) -> Result<PipeHydraulicLength, CalcError> {
    let valve_equiv_m = plan_valves(project, tables, opts)?
        .0
        .get(&pipe.id)
        .copied()
        .unwrap_or(0.0);
    pipe_hydraulic_length_with_valve(project, tables, opts, pipe, valve_equiv_m)
}

/// Hydraulic lengths of **every** pipe with the inline-valve plan built
/// **once** (report/PDF/CSV render helper).
///
/// [`pipe_hydraulic_length`] plans all valves for every call; the renderers
/// call it once per row, which is O(P·V) per render. The
/// values are identical: the same valve plan is used for every
/// pipe. Pipes whose length cannot be priced are absent (the renderers print
/// `–`, exactly like `pipe_hydraulic_length(..).ok()`).
pub fn pipe_hydraulic_lengths(
    project: &Project,
    tables: &ProjectTables,
    opts: &CalcOptions,
) -> BTreeMap<PipeId, PipeHydraulicLength> {
    let Ok((valve_extra, _)) = plan_valves(project, tables, opts) else {
        return BTreeMap::new();
    };
    project
        .network
        .pipes
        .values()
        .filter_map(|pipe| {
            pipe_hydraulic_length_with_valve(
                project,
                tables,
                opts,
                pipe,
                valve_extra.get(&pipe.id).copied().unwrap_or(0.0),
            )
            .ok()
            .map(|lengths| (pipe.id, lengths))
        })
        .collect()
}

/// [`pipe_hydraulic_length`] with the inline valve's already `k_C`-corrected
/// equivalent length supplied by the caller (the solver already planned every
/// valve in [`build_hyd_network`]).
fn pipe_hydraulic_length_with_valve(
    project: &Project,
    tables: &ProjectTables,
    opts: &CalcOptions,
    pipe: &Pipe,
    valve_equiv_m: f64,
) -> Result<PipeHydraulicLength, CalcError> {
    let c = pipe_c_factor(project, opts, pipe);
    let k_c = equivalent_length_factor(project, opts, c);
    // An element-stored fitting length wins over the table.
    // The stored total is the run's final hydraulic length,
    // so it already carries the `k_C` correction and is used unchanged.
    let fittings_m = match pipe.fittings_length_override {
        Some(stored) => stored.m().max(0.0),
        None => {
            pipe.fittings.iter().try_fold(0.0f64, |sum, count| {
                fitting_equivalent_m(project, tables, opts, pipe, count.kind, count.count)
                    .map(|metres| sum + metres)
            })? * k_c
        }
    };

    let custom_m: f64 = pipe
        .custom_fittings
        .iter()
        .map(spri_model::CustomFitting::total_length_m)
        .sum();
    let reducers: u32 = pipe
        .fittings
        .iter()
        .filter(|fitting| fitting.kind == spri_model::FittingKind::Reducer)
        .map(|fitting| fitting.count)
        .sum();
    let reducer_length_m = if pipe.reducer_equivalent_length.m() > 0.0 {
        pipe.reducer_equivalent_length.m()
    } else {
        project.header.reducer_equivalent_length_m
    };
    // The stored fitting length is the pipe's complete fitting loss: it already
    // contains the priced `Ventil` count and any reducer, so neither a valve
    // element's equivalent length nor the reducer length is added again while
    // it is set. Custom fittings are not part of the stored
    // total and stay additive.
    let stored = pipe.fittings_length_override.is_some();
    // A reducer in a pump suction line has its own length (VdS CEA 4001 Table
    // VdS suction-reducer table), priced on the pipe before the reduction; elsewhere the reducer
    // length (usually 0) applies.
    let suction = suction_reducer_m(project, opts, pipe);
    let reducer_m = if stored {
        0.0
    } else if let Some(suction_m) = suction {
        // The VdS suction-reducer table is a C = 120 length like the fitting table.
        suction_m * k_c
    } else {
        f64::from(reducers) * reducer_length_m.max(0.0)
    };
    let valve_equiv_m = if stored { 0.0 } else { valve_equiv_m };
    Ok(PipeHydraulicLength {
        length_m: pipe.length.m(),
        equivalent_m: pipe.extra_equivalent_length.m()
            + custom_m
            + reducer_m
            + fittings_m
            + valve_equiv_m,
    })
}

/// Equivalent length of the pump-suction reducers priced on `pipe` (VdS CEA
/// 4001 suction-reducer table), `None` when `pipe` is not in a pump suction line or the
/// applied standard is not VdS.
///
/// A suction line is the unbranched run of pipes from a pump's node to a
/// supply node. Water flows from the supply to the pump; where the size drops
/// from one pipe to the next, the reduction's length belongs to the upstream
/// (larger) pipe, scaled by the number of nominal-size steps. A suction-line
/// pipe without such a reduction gets `Some(0.0)`, so its drawn reducer
/// fittings are not priced a second time.
pub(crate) fn suction_reducer_m(project: &Project, opts: &CalcOptions, pipe: &Pipe) -> Option<f64> {
    let network = &project.network;
    if network.pumps.is_empty() {
        return None;
    }
    let standard = pipe_standard(project, opts).to_ascii_lowercase();
    if !(standard.contains("vds") || standard.contains("cea")) {
        return None;
    }
    let mut at_node: BTreeMap<NodeId, Vec<PipeId>> = BTreeMap::new();
    for candidate in network.pipes.values() {
        at_node
            .entry(candidate.from)
            .or_default()
            .push(candidate.id);
        at_node.entry(candidate.to).or_default().push(candidate.id);
    }
    let supply_nodes: std::collections::BTreeSet<NodeId> = network
        .supplies
        .values()
        .map(|supply| supply.node)
        .collect();
    for pump_node in network.pumps.values().filter_map(|pump| pump.node) {
        for &first in at_node.get(&pump_node).into_iter().flatten() {
            // Walk away from the pump through unbranched nodes.
            let mut chain = vec![first];
            let mut node = pump_node;
            let mut current = first;
            let reaches_supply = loop {
                let Some(next_node) = network.pipes.get(&current).and_then(|p| other_end(p, node))
                else {
                    break false;
                };
                if supply_nodes.contains(&next_node) {
                    break true;
                }
                let around = at_node.get(&next_node).map_or(&[][..], Vec::as_slice);
                let onward: Vec<PipeId> =
                    around.iter().copied().filter(|id| *id != current).collect();
                if onward.len() != 1 || chain.contains(&onward[0]) || chain.len() > 10_000 {
                    break false;
                }
                node = next_node;
                current = onward[0];
                chain.push(current);
            };
            if !reaches_supply {
                continue;
            }
            let Some(index) = chain.iter().position(|id| *id == pipe.id) else {
                continue;
            };
            // `chain[index - 1]` is the next pipe downstream (towards the pump).
            let Some(downstream) = index
                .checked_sub(1)
                .and_then(|i| network.pipes.get(&chain[i]))
            else {
                return Some(0.0);
            };
            let length = spri_catalog::suction_reducers::reduction_steps(
                pipe.nominal_dn,
                downstream.nominal_dn,
            )
            .and_then(|steps| {
                spri_catalog::suction_reducers::vds_suction_reducer_length_m(pipe.nominal_dn, steps)
            })
            .unwrap_or(0.0);
            return Some(length);
        }
    }
    None
}

/// Assembled solver link data for one pipe:
/// `(length_m, equiv_length_m, diameter_m, c)`.
///
/// `valve_equiv_m` is the already `k_C`-corrected equivalent length of an
/// inline valve placed on this pipe; the pipe's own
/// fittings come from the same [`pipe_hydraulic_length_with_valve`].
pub(crate) fn pipe_link_parameters(
    project: &Project,
    tables: &ProjectTables,
    opts: &CalcOptions,
    pipe: &Pipe,
    valve_equiv_m: f64,
) -> Result<(f64, f64, f64, f64), CalcError> {
    let diameter_m = pipe_inner_diameter_m(project, tables, opts, pipe)?;
    let lengths = pipe_hydraulic_length_with_valve(project, tables, opts, pipe, valve_equiv_m)?;
    Ok((
        lengths.length_m,
        lengths.equivalent_m,
        diameter_m,
        pipe_c_factor(project, opts, pipe),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::build_hyd_network_with_table;
    use crate::options::valve_kind_from_anlagenart;
    use spri_catalog::default_equivalent_table;
    use spri_hydraulics::types::{HydNetwork, HydNodeKind, LinkLaw};
    use spri_model::ids::{EmitterId, SupplyId};
    use spri_model::network::{EmitterKind, FittingCount, Node, PipeRole};
    use spri_model::network::{Supply, SupplyKind};
    use spri_model::units::{Flow, KFactor, Length, Pressure};
    use spri_model::Emitter;

    /// Two nodes, one DN50 pipe with fittings, one sprinkler beyond a
    /// zero-length stub, fixed supply — the shape of an imported drawing.
    fn synthetic_project() -> Project {
        let mut project = Project::new();
        let feed = NodeId::new();
        let joint = NodeId::new();
        let stub_target = NodeId::new();
        project.network.insert_node(Node::new(feed, "1"));
        project.network.insert_node(Node::new(joint, "2"));
        project.network.insert_node(Node::new(stub_target, "3"));
        project
            .network
            .nodes
            .get_mut(&joint)
            // Invariant: just inserted.
            .expect("joint node")
            .elevation = Length::from_m(2.0);
        // The stub target sits at the joint's point (the importer copies the
        // source's z onto the stub node).
        project
            .network
            .nodes
            .get_mut(&stub_target)
            // Invariant: just inserted.
            .expect("stub target node")
            .elevation = Length::from_m(2.0);

        let mut main = Pipe::new(PipeId::new(), "Z 1-1", feed, joint, PipeRole::Zuleitung);
        main.nominal_dn = 50;
        main.inner_diameter = Length::from_mm(53.0);
        main.length = Length::from_m(10.0);
        main.c_factor = Some(120.0);
        main.fittings = vec![
            FittingCount::new(FittingKind::Winkel, 2),
            FittingCount::new(FittingKind::Ventil, 1),
        ];
        project.network.insert_pipe(main);

        let stub = Pipe::new(
            PipeId::new(),
            "stub",
            joint,
            stub_target,
            PipeRole::Strangrohr,
        );
        project.network.insert_pipe(stub);

        let mut sprinkler = Emitter::new(
            EmitterId::new(),
            "S5001",
            EmitterKind::Sprinkler,
            stub_target,
        );
        sprinkler.k_factor = KFactor::from_l_min_bar(80.0, 0.5);
        project.network.insert_emitter(sprinkler);

        let mut supply = Supply::new(SupplyId::new(), "E0", feed);
        supply.kind = SupplyKind::FixedPressure(Pressure::from_bar(6.0));
        project.network.insert_supply(supply);
        project
    }

    fn catalog() -> spri_catalog::EquivalentLengthTable {
        default_equivalent_table()
    }

    /// The one non-ideal pipe of [`synthetic_project`].
    fn main_pipe(project: &mut Project) -> &mut Pipe {
        project
            .network
            .pipes
            .values_mut()
            .find(|pipe| !is_ideal_connector(pipe))
            .expect("main pipe")
    }

    #[test]
    fn one_valve_plan_matches_the_per_pipe_lengths() {
        // The render helper plans the valves once and must
        // produce exactly the same per-pipe numbers as the single-pipe call.
        let mut project = Project::new();
        project
            .tables
            .set_equivalent_table(spri_catalog::project_tables::from_equivalent_table(
                &catalog(),
                spri_model::TableSource::BuiltIn { table_id: 1 },
                "test",
                "test",
            ));
        let feed = NodeId::new();
        let joint = NodeId::new();
        let far = NodeId::new();
        project.network.insert_node(Node::new(feed, "1"));
        project.network.insert_node(Node::new(joint, "2"));
        project.network.insert_node(Node::new(far, "3"));
        // DN 80: the size the open table has a published wet alarm valve for.
        for (from, to, number) in [(feed, joint, "R 1-2"), (joint, far, "R 2-3")] {
            let mut pipe = Pipe::new(PipeId::new(), number, from, to, PipeRole::Strangrohr);
            pipe.nominal_dn = 80;
            pipe.inner_diameter = Length::from_mm(82.5);
            pipe.length = Length::from_m(10.0);
            project.network.insert_pipe(pipe);
        }
        project.network.insert_emitter(Emitter::new(
            EmitterId::new(),
            "S1",
            EmitterKind::Sprinkler,
            far,
        ));
        let mut supply = Supply::new(SupplyId::new(), "E0", feed);
        supply.kind = SupplyKind::FixedPressure(Pressure::from_bar(6.0));
        project.network.insert_supply(supply);
        let mut valve = Valve::new(ValveId::new(), "V1", ValveKind::WetAlarm);
        valve.from = Some(joint);
        valve.to = Some(joint);
        project.network.insert_valve(valve);

        let options = CalcOptions::default();
        let plan = pipe_hydraulic_lengths(&project, &project.tables, &options);
        assert_eq!(plan.len(), project.network.pipes.len());
        for pipe in project.network.pipes.values() {
            let single = pipe_hydraulic_length(&project, &project.tables, &options, pipe)
                .expect("single pipe length");
            assert_eq!(plan[&pipe.id], single, "pipe {}", pipe.number);
        }
        assert!(
            plan.values().any(|length| length.equivalent_m > 0.0),
            "the fixture prices the valve"
        );
    }

    #[test]
    fn project_table_prices_w_from_its_own_column() {
        // A pipe without an explicit series is priced
        // from the project's AEQUIVAL table. `W` (Winkel, screwed elbow) must
        // come from `W_`, not from the welded bend `B_`.
        let mut project = synthetic_project();
        project.header.standard = "VdS CEA 4001".to_string();
        {
            let pipe = main_pipe(&mut project);
            pipe.material = None;
            pipe.nominal_dn = 32;
            pipe.inner_diameter = Length::from_mm(37.8);
            pipe.fittings = vec![FittingCount::new(FittingKind::Winkel, 1)];
        }
        let (net, _) = build_hyd_network_with_table(&project, &catalog(), &CalcOptions::default())
            .expect("build");
        let LinkLaw::Pipe { equiv_length_m, .. } = &net.links[0].law else {
            panic!("pipe law");
        };
        // AEQUIVAL DN32: `W_` = 1.04 m; the welded `B_` is 0.49 m.
        assert!(
            (equiv_length_m - 1.04).abs() < 1e-12,
            "Winkel priced at {equiv_length_m} m, expected 1.04 m from W_"
        );
    }

    #[test]
    fn pipe_size_variant_uses_its_own_table_and_45_degree_column() {
        let mut project = synthetic_project();
        project.header.standard = "NFPA 13".to_string();
        {
            let pipe = main_pipe(&mut project);
            pipe.material = Some("sch40".to_string());
            pipe.nominal_dn = 50;
            pipe.inner_diameter = Length::zero();
            pipe.fittings = vec![FittingCount::new(FittingKind::Bogen45, 1)];
        }
        let (net, _) = build_hyd_network_with_table(&project, &catalog(), &CalcOptions::default())
            .expect("build");
        let LinkLaw::Pipe {
            equiv_length_m,
            diameter_m,
            ..
        } = &net.links[0].law
        else {
            panic!("pipe law");
        };
        // NFPA Table 28.2.3.1.1 DN50: 45° = 0.6 m, not the 1.5 m 90° elbow.
        assert!((equiv_length_m - 0.6).abs() < 1e-12, "{equiv_length_m}");
        // Schedule 40 2" inner diameter = 52.5 mm.
        assert!((diameter_m - 0.0525).abs() < 1e-12, "{diameter_m}");

        // Schedule 10 has its own inner diameter for the same DN.
        main_pipe(&mut project).material = Some("sch10".to_string());
        let (net, _) = build_hyd_network_with_table(&project, &catalog(), &CalcOptions::default())
            .expect("build");
        let LinkLaw::Pipe { diameter_m, .. } = &net.links[0].law else {
            panic!("pipe law");
        };
        assert!((diameter_m - 0.0548).abs() < 1e-12, "{diameter_m}");
    }

    #[test]
    fn missing_series_row_names_series_dn_and_pipe() {
        // A missing series row must fail with
        // the series, DN, pipe number and a concrete alternative.
        let mut project = synthetic_project();
        project.header.standard = "NFPA 13".to_string();
        {
            let pipe = main_pipe(&mut project);
            pipe.material = Some("sch30".to_string());
            pipe.nominal_dn = 50;
            pipe.inner_diameter = Length::zero();
            pipe.fittings.clear();
        }
        let error = build_hyd_network_with_table(&project, &catalog(), &CalcOptions::default())
            .expect_err("Sch 30 has no DN 50 row");
        let CalcError::InnerDiameterMissing { problems } = &error else {
            panic!("unexpected error: {error}");
        };
        assert_eq!(problems.len(), 1, "{problems:?}");
        let problem = &problems[0];
        assert_eq!(problem.series, "Sch30");
        assert_eq!(problem.dn, 50);
        assert_eq!(problem.suggestion, "Sch40");
        assert_eq!(problem.pipes, vec!["Z 1-1".to_string()]);
        let text = error.to_string();
        assert!(
            text.contains("Sch30") && text.contains("DN 50") && text.contains("Sch40"),
            "{text}"
        );
    }

    #[test]
    fn ideal_stubs_merge_nodes_and_keep_real_links() {
        let project = synthetic_project();
        let (net, map) =
            build_hyd_network_with_table(&project, &catalog(), &CalcOptions::default())
                .expect("build");

        // 3 model nodes, stub merged → 2 solver nodes.
        assert_eq!(map.node_ids.len(), 2);
        let stub = project
            .network
            .pipes
            .values()
            .find(|pipe| is_ideal_connector(pipe))
            .expect("stub");
        assert_eq!(
            map.node(stub.from),
            map.node(stub.to),
            "both stub endpoints share one solver index"
        );
        // One real link (the main); no link for the stub.
        assert_eq!(net.links.len(), 1);
        assert_eq!(map.ideal_pipes, vec![stub.id]);
        assert!(!map.pipe_link.contains_key(&stub.id));
        // Every model node still maps somewhere (results map back to both).
        assert_eq!(map.node_index.len(), 3);
        assert!(map.node(stub.to).is_some());
    }

    #[test]
    fn assembled_length_follows_req_011() {
        let mut project = synthetic_project();
        let (net, _) = build_hyd_network_with_table(&project, &catalog(), &CalcOptions::default())
            .expect("build");
        let LinkLaw::Pipe {
            length_m,
            equiv_length_m,
            diameter_m,
            friction,
        } = &net.links[0].law
        else {
            panic!("expected a pipe law");
        };
        // L = 10 + (2×W_50 1.46 + N_50 0)·k_C(120) = 10 + 2.92 (no manufacturer
        // publishes a DN 50 wet alarm valve, so its column is 0).
        assert_eq!(*length_m, 10.0);
        assert!((equiv_length_m - 2.92).abs() < 1e-12, "{equiv_length_m}");
        assert!((diameter_m - 0.053).abs() < 1e-12);
        assert_eq!(
            friction,
            &FrictionModel::HazenWilliams {
                c: 120.0,
                form: HwForm::TruncatedConstant
            }
        );

        // k_C with C = 140: (140/120)^1.85 scales the fitting part only.
        main_pipe(&mut project).c_factor = Some(140.0);
        let (net, _) = build_hyd_network_with_table(&project, &catalog(), &CalcOptions::default())
            .expect("build");
        let LinkLaw::Pipe {
            length_m,
            equiv_length_m,
            ..
        } = &net.links[0].law
        else {
            panic!("expected a pipe law");
        };
        let k_c = (140.0f64 / 120.0).powf(1.85);
        assert_eq!(*length_m, 10.0);
        assert!(
            (equiv_length_m - 2.92 * k_c).abs() < 1e-12,
            "{equiv_length_m}"
        );

        // Flag off → no C correction (compat switch).
        let options = CalcOptions {
            apply_c_correction: false,
            ..CalcOptions::default()
        };
        let (net, _) = build_hyd_network_with_table(&project, &catalog(), &options).expect("build");
        let LinkLaw::Pipe { equiv_length_m, .. } = &net.links[0].law else {
            panic!("pipe law");
        };
        assert!((equiv_length_m - 2.92).abs() < 1e-12, "{equiv_length_m}");
    }

    #[test]
    fn valve_column_follows_system_type() {
        let options_wet = CalcOptions::default();
        let options_dry = CalcOptions {
            valve_kind: valve_kind_from_anlagenart(5), // deluge
            ..CalcOptions::default()
        };
        let project = synthetic_project();
        let (net_wet, _) =
            build_hyd_network_with_table(&project, &catalog(), &options_wet).expect("wet");
        let (net_dry, _) =
            build_hyd_network_with_table(&project, &catalog(), &options_dry).expect("dry");
        let equiv = |net: &HydNetwork| match &net.links[0].law {
            LinkLaw::Pipe { equiv_length_m, .. } => *equiv_length_m,
            _ => panic!("pipe law"),
        };
        // DN50: N_ = 0 (wet, unpublished) vs P_ = 3.10 (deluge); fittings 2×W = 2.92
        // either way.
        assert!(
            (equiv(&net_wet) - 2.92).abs() < 1e-12,
            "{}",
            equiv(&net_wet)
        );
        assert!(
            (equiv(&net_dry) - (2.92 + 3.10)).abs() < 1e-12,
            "{}",
            equiv(&net_dry)
        );
    }

    #[test]
    fn zero_arm_over_length_gets_the_auto_fill() {
        let mut project = synthetic_project();
        let emitter_id = *project
            .network
            .emitters
            .keys()
            .next()
            .expect("synthetic emitter");
        project
            .network
            .emitters
            .get_mut(&emitter_id)
            .expect("emitter")
            .connection = Some(spri_model::EmitterConnection {
            equivalent_length_m: 0.0,
            nominal_dn: 25,
            c_factor: None,
            height_m: 0.0,
            elbow_count: 0,
            series: None,
        });
        let (net, map) =
            build_hyd_network_with_table(&project, &catalog(), &CalcOptions::default())
                .expect("build");
        let head = map.emitter_node[&emitter_id];
        let arm = net
            .links
            .iter()
            .find(|link| link.to == head)
            .expect("arm-over link");
        let LinkLaw::Pipe {
            length_m,
            equiv_length_m,
            diameter_m,
            ..
        } = &arm.law
        else {
            panic!("arm-over pipe law");
        };
        // The historical profile: a stored connection length of 0 is a real zero-length
        // pipe, so the solver's auto-fill sets it.
        let expected_m = zero_length_auto_fill_m(*diameter_m * 1000.0);
        assert_eq!(*length_m, expected_m);
        assert_eq!(*equiv_length_m, 0.0);
        assert!(expected_m > 0.0);
    }

    #[test]
    fn spri_calc6_keeps_zero_length_connection_on_the_tee_node() {
        let mut project = synthetic_project();
        let emitter_id = *project
            .network
            .emitters
            .keys()
            .next()
            .expect("synthetic emitter");
        project
            .network
            .emitters
            .get_mut(&emitter_id)
            .expect("emitter")
            .connection = Some(spri_model::EmitterConnection {
            equivalent_length_m: 0.0,
            nominal_dn: 25,
            c_factor: None,
            height_m: 0.0,
            elbow_count: 0,
            series: None,
        });
        let options = CalcOptions::with_profile(spri_hydraulics::CompatProfile::Production);
        let (net, map) =
            build_hyd_network_with_table(&project, &catalog(), &options).expect("build");
        // The production profile keeps the connection on the emitter: no loss,
        // no virtual head node.
        let tee = project.network.emitters[&emitter_id].node;
        assert_eq!(map.emitter_node[&emitter_id], map.node(tee).expect("tee"));
        assert_eq!(net.nodes.len(), 2);
    }

    #[test]
    fn arm_over_connection_adds_a_virtual_head_and_link() {
        let mut project = synthetic_project();
        let emitter_id = *project
            .network
            .emitters
            .keys()
            .next()
            .expect("synthetic emitter");
        project
            .network
            .emitters
            .get_mut(&emitter_id)
            .expect("emitter")
            .connection = Some(spri_model::EmitterConnection {
            equivalent_length_m: 1.2,
            nominal_dn: 25,
            c_factor: Some(130.0),
            height_m: 0.0,
            elbow_count: 0,
            series: None,
        });
        let (net, map) =
            build_hyd_network_with_table(&project, &catalog(), &CalcOptions::default())
                .expect("build");
        let head = map.emitter_node[&emitter_id];
        assert!(net.emitters.iter().any(|emitter| emitter.node == head));
        // main + arm-over = 2 links; head sits on the tee's elevation.
        assert_eq!(net.links.len(), 2);
        let arm = net
            .links
            .iter()
            .find(|link| link.to == head)
            .expect("arm-over link");
        match &arm.law {
            LinkLaw::Pipe {
                length_m,
                equiv_length_m,
                diameter_m,
                friction,
            } => {
                assert_eq!(*length_m, 1.2);
                assert_eq!(*equiv_length_m, 0.0);
                let expected = catalog().inner_diameter(25).expect("DN 25").m();
                assert!((diameter_m - expected).abs() < 1e-12);
                assert!(matches!(
                    friction,
                    FrictionModel::HazenWilliams { c, .. } if (*c - 130.0).abs() < 1e-12
                ));
            }
            other => panic!("expected a pipe law, got {other:?}"),
        }
        assert_eq!(net.nodes[head].elevation_m, 2.0);
    }

    #[test]
    fn arm_over_height_moves_the_virtual_head_node() {
        // `height_m` is the connection's stored static head
        // (positive = head above the tee). The head node sits at tee + height
        // on every profile, so the link's static term is exactly that head.
        for profile in [
            spri_hydraulics::CompatProfile::Classic2009,
            spri_hydraulics::CompatProfile::Production,
            spri_hydraulics::CompatProfile::Exact,
        ] {
            let mut project = synthetic_project();
            let emitter_id = *project
                .network
                .emitters
                .keys()
                .next()
                .expect("synthetic emitter");
            project
                .network
                .emitters
                .get_mut(&emitter_id)
                .expect("emitter")
                .connection = Some(spri_model::EmitterConnection {
                equivalent_length_m: 0.5,
                nominal_dn: 25,
                c_factor: None,
                height_m: 0.3,
                elbow_count: 0,
                series: None,
            });
            let options = CalcOptions::with_profile(profile);
            let (net, map) =
                build_hyd_network_with_table(&project, &catalog(), &options).expect("build");
            let head = map.emitter_node[&emitter_id];
            assert!(
                (net.nodes[head].elevation_m - 2.3).abs() < 1e-12,
                "{profile:?}: {}",
                net.nodes[head].elevation_m
            );
        }
    }

    #[test]
    fn height_only_connection_exists_on_the_exact_profile_without_auto_fill() {
        // A folded DAT stub may have a height and zero length. A riser is at
        // least as long as it is high:
        // a pipe of length |h| that still carries the height.
        let mut project = synthetic_project();
        let emitter_id = *project
            .network
            .emitters
            .keys()
            .next()
            .expect("synthetic emitter");
        project
            .network
            .emitters
            .get_mut(&emitter_id)
            .expect("emitter")
            .connection = Some(spri_model::EmitterConnection {
            equivalent_length_m: 0.0,
            nominal_dn: 25,
            c_factor: None,
            height_m: 2.5,
            elbow_count: 0,
            series: None,
        });
        let options = CalcOptions::with_profile(spri_hydraulics::CompatProfile::Production);
        let (net, map) =
            build_hyd_network_with_table(&project, &catalog(), &options).expect("build");
        let head = map.emitter_node[&emitter_id];
        assert!((net.nodes[head].elevation_m - 4.5).abs() < 1e-12);
        let arm = net
            .links
            .iter()
            .find(|link| link.to == head)
            .expect("arm-over link");
        match &arm.law {
            LinkLaw::Pipe { length_m, .. } => assert_eq!(*length_m, 2.5),
            other => panic!("expected a riser pipe, got {other:?}"),
        }
    }

    #[test]
    fn missing_dn_is_a_req_010_error() {
        let mut project = synthetic_project();
        {
            let pipe = main_pipe(&mut project);
            pipe.nominal_dn = 77;
            pipe.inner_diameter = Length::zero();
        }
        let error = build_hyd_network_with_table(&project, &catalog(), &CalcOptions::default())
            .expect_err("DN 77 is not in the table");
        assert!(matches!(
            error,
            CalcError::InnerDiameterMissing { .. }
                | CalcError::EquivalentLengthMissing { dn: 77, .. }
        ));
        assert!(
            error.to_string().contains("nicht vorhanden")
                || error.to_string().contains("no catalog row for DN 77")
        );
    }

    #[test]
    fn supply_and_emitter_kinds() {
        let project = synthetic_project();
        let (net, _) = build_hyd_network_with_table(&project, &catalog(), &CalcOptions::default())
            .expect("build");
        assert_eq!(net.nodes.len(), 2);
        let fixed = net
            .nodes
            .iter()
            .find(|node| matches!(node.kind, HydNodeKind::FixedHead { .. }))
            .expect("supply node");
        assert!(matches!(
            fixed.kind,
            HydNodeKind::FixedHead { pressure_pa } if (pressure_pa - 600_000.0).abs() < 1e-9
        ));
        assert_eq!(net.emitters.len(), 1);
        let emitter = &net.emitters[0];
        assert!((emitter.exponent - 0.5).abs() < 1e-15);
        assert!(
            (emitter.k - KFactor::from_l_min_bar(80.0, 0.5).si()).abs() < 1e-18,
            "{}",
            emitter.k
        );
        assert_eq!(
            net.nodes[emitter.node].elevation_m, 2.0,
            "component elevation"
        );
    }

    #[test]
    fn custom_fitting_length_adds_to_the_pipe_equivalent_length() {
        let mut project = synthetic_project();
        let catalog = catalog();
        // The pipe map is unordered: take the first pipe the builder can price, deterministically.
        let mut ids: Vec<_> = project.network.pipes.keys().copied().collect();
        ids.sort();
        let (pipe_id, base) = ids
            .into_iter()
            .find_map(|id| {
                let pipe = project.network.pipes.get(&id)?;
                pipe_link_parameters(
                    &project,
                    &crate::project_tables_from_table(&catalog),
                    &CalcOptions::default(),
                    pipe,
                    0.0,
                )
                .ok()
                .map(|params| (id, params.1))
            })
            .expect("a priceable pipe");
        project
            .network
            .pipes
            .get_mut(&pipe_id)
            .expect("pipe")
            .custom_fittings
            .push(spri_model::CustomFitting::new(
                "SIHI valve",
                2,
                Length::from_m(1.25),
            ));
        let with_custom = {
            let pipe = project.network.pipes.get(&pipe_id).expect("pipe");
            pipe_link_parameters(
                &project,
                &crate::project_tables_from_table(&catalog),
                &CalcOptions::default(),
                pipe,
                0.0,
            )
            .expect("with custom")
            .1
        };
        assert!((with_custom - base - 2.5).abs() < 1e-12);
    }

    #[test]
    fn a_pump_suction_reducer_is_priced_on_the_pipe_before_it() {
        // tank → DN200 → DN150 → pump → DN100 → sprinkler side: the DN200 → DN150
        // reduction in the suction line is the VdS suction-reducer table's 15 m on the DN200 pipe;
        // the DN150 → DN100 change downstream of the pump is not priced.
        let mut project = Project::new();
        project.header.standard = "VdS CEA 4001".to_string();
        let nodes: Vec<NodeId> = (0..4).map(|_| NodeId::new()).collect();
        for (i, node) in nodes.iter().enumerate() {
            project.network.insert_node(Node::new(*node, i.to_string()));
        }
        project
            .network
            .insert_supply(Supply::new(SupplyId::new(), "tank", nodes[0]));
        let mut pipe = |from: usize, to: usize, dn: i32| {
            let mut pipe = Pipe::new(
                PipeId::new(),
                "P",
                nodes[from],
                nodes[to],
                PipeRole::Zuleitung,
            );
            pipe.nominal_dn = dn;
            pipe.length = Length::from_m(2.0);
            pipe.c_factor = Some(120.0);
            let id = pipe.id;
            project.network.insert_pipe(pipe);
            id
        };
        let dn200 = pipe(0, 1, 200);
        let dn150 = pipe(1, 2, 150);
        let dn100 = pipe(2, 3, 100);
        let mut pump = spri_model::network::Pump::new(spri_model::ids::PumpId::new(), "P1");
        pump.node = Some(nodes[2]);
        project.network.pumps.insert(pump.id, pump);
        let opts = CalcOptions::default();
        let priced = |id: PipeId| suction_reducer_m(&project, &opts, &project.network.pipes[&id]);
        assert_eq!(priced(dn200), Some(15.0));
        assert_eq!(priced(dn150), Some(0.0));
        assert_eq!(
            priced(dn100),
            None,
            "downstream of the pump: no suction reducer"
        );
        let mut nfpa = project.clone();
        nfpa.header.standard = "NFPA 13".to_string();
        assert_eq!(
            suction_reducer_m(&nfpa, &opts, &nfpa.network.pipes[&dn200]),
            None,
            "the suction-reducer table is a VdS rule"
        );
    }

    #[test]
    fn reducer_equivalent_length_uses_pipe_override_then_project_default() {
        let mut project = synthetic_project();
        project.header.reducer_equivalent_length_m = 0.4;
        let catalog = catalog();
        let mut ids: Vec<_> = project.network.pipes.keys().copied().collect();
        ids.sort();
        let pipe_id = ids
            .into_iter()
            .find(|id| {
                project.network.pipes.get(id).is_some_and(|pipe| {
                    pipe_link_parameters(
                        &project,
                        &crate::project_tables_from_table(&catalog),
                        &CalcOptions::default(),
                        pipe,
                        0.0,
                    )
                    .is_ok()
                })
            })
            .expect("a priceable pipe");
        let base = {
            let pipe = project.network.pipes.get(&pipe_id).expect("pipe");
            pipe_link_parameters(
                &project,
                &crate::project_tables_from_table(&catalog),
                &CalcOptions::default(),
                pipe,
                0.0,
            )
            .expect("base")
            .1
        };
        {
            let pipe = project.network.pipes.get_mut(&pipe_id).expect("pipe");
            pipe.fittings.push(spri_model::FittingCount::new(
                spri_model::FittingKind::Reducer,
                2,
            ));
        }
        let with_default = {
            let pipe = project.network.pipes.get(&pipe_id).expect("pipe");
            pipe_link_parameters(
                &project,
                &crate::project_tables_from_table(&catalog),
                &CalcOptions::default(),
                pipe,
                0.0,
            )
            .expect("default")
            .1
        };
        assert!((with_default - base - 0.8).abs() < 1e-12);
        project
            .network
            .pipes
            .get_mut(&pipe_id)
            .expect("pipe")
            .reducer_equivalent_length = Length::from_m(0.1);
        let with_override = {
            let pipe = project.network.pipes.get(&pipe_id).expect("pipe");
            pipe_link_parameters(
                &project,
                &crate::project_tables_from_table(&catalog),
                &CalcOptions::default(),
                pipe,
                0.0,
            )
            .expect("override")
            .1
        };
        assert!((with_override - base - 0.2).abs() < 1e-12);
    }

    #[test]
    fn fixed_pressure_supply_is_the_solver_fixed_head() {
        let mut project = synthetic_project();
        project
            .network
            .supplies
            .values_mut()
            .next()
            .expect("supply")
            .kind = SupplyKind::FixedPressure(Pressure::from_bar(6.0));
        let (net, _) = build_hyd_network_with_table(&project, &catalog(), &CalcOptions::default())
            .expect("build");
        assert!(net.nodes.iter().any(|node| matches!(
            node.kind,
            HydNodeKind::FixedHead { pressure_pa } if (pressure_pa - 600_000.0).abs() < 1e-6
        )));
    }

    #[test]
    fn tank_supply_uses_static_head() {
        let mut project = synthetic_project();
        project
            .network
            .supplies
            .values_mut()
            .next()
            .expect("supply")
            .kind = SupplyKind::Tank {
            level_m: Length::from_m(10.0),
        };
        let (net, _) = build_hyd_network_with_table(&project, &catalog(), &CalcOptions::default())
            .expect("build");
        // 0.0981 bar/m × 10 m = 0.981 bar (historical profile).
        assert!(net.nodes.iter().any(|node| matches!(
            node.kind,
            HydNodeKind::FixedHead { pressure_pa } if (pressure_pa - 98_100.0).abs() < 1e-6
        )));
    }

    #[test]
    fn curve_supply_becomes_reservoir_plus_pump_link() {
        let mut project = synthetic_project();
        project
            .network
            .supplies
            .values_mut()
            .next()
            .expect("supply")
            .kind = SupplyKind::Curve(vec![
            spri_model::SupplyPoint {
                flow: Flow::zero(),
                pressure: Pressure::from_bar(8.0),
            },
            spri_model::SupplyPoint {
                flow: Flow::from_l_min(5000.0),
                pressure: Pressure::from_bar(5.0),
            },
        ]);
        let (net, map) =
            build_hyd_network_with_table(&project, &catalog(), &CalcOptions::default())
                .expect("build");
        // 2 model nodes + 1 reservoir = 3 solver nodes; main + pump = 2 links.
        assert_eq!(net.nodes.len(), 3);
        assert_eq!(net.links.len(), 2);
        assert!(net
            .links
            .iter()
            .any(|link| matches!(link.law, LinkLaw::Pump { .. })));
        assert_eq!(map.link_pipes.len(), 2);
        assert!(
            map.link_pipes.contains(&None),
            "pump link has no model pipe"
        );
    }

    #[test]
    fn pipe_c_factor_matches_the_solver_resolution() {
        // The CSV C column must use the solver's one resolver:
        // pipe override → options (run snapshot) → header → 120.
        let mut project = synthetic_project();
        // No per-pipe override: the options/run snapshot wins.
        project
            .network
            .pipes
            .values_mut()
            .next()
            .expect("pipe")
            .c_factor = None;
        let pipe = project.network.pipes.values().next().expect("pipe");
        let options = CalcOptions {
            c_value_default: Some(100.0),
            ..CalcOptions::default()
        };
        assert_eq!(pipe_c_factor(&project, &options, pipe), 100.0);
        let mut unset = synthetic_project();
        unset.header.c_value_default = 0.0;
        unset
            .network
            .pipes
            .values_mut()
            .next()
            .expect("pipe")
            .c_factor = None;
        let pipe = unset.network.pipes.values().next().expect("pipe");
        assert_eq!(pipe_c_factor(&unset, &CalcOptions::default(), pipe), 120.0);
    }

    #[test]
    fn hydrant_becomes_a_fixed_demand() {
        let mut project = synthetic_project();
        let extra = NodeId::new();
        project.network.insert_node(Node::new(extra, "9"));
        let feed = project
            .network
            .supplies
            .values()
            .next()
            .expect("supply")
            .node;
        let mut spur = Pipe::new(
            PipeId::new(),
            "V 1-9",
            feed,
            extra,
            PipeRole::Verteilerleitung,
        );
        spur.nominal_dn = 50;
        spur.inner_diameter = Length::from_mm(53.0);
        spur.length = Length::from_m(1.0);
        project.network.insert_pipe(spur);

        let mut hydrant = Emitter::new(EmitterId::new(), "H1", EmitterKind::Hydrant, extra);
        hydrant.min_flow = Flow::from_l_min(150.0);
        project.network.insert_emitter(hydrant);

        let (net, map) =
            build_hyd_network_with_table(&project, &catalog(), &CalcOptions::default())
                .expect("build");
        let index = map.node(extra).expect("indexed");
        assert!(matches!(
            net.nodes[index].kind,
            HydNodeKind::Junction { demand_m3s } if (demand_m3s - 150.0 / 60_000.0).abs() < 1e-12
        ));
    }
}
