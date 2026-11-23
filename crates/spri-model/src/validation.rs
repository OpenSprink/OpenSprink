//! Network validation (Regelprüfung): dangling references, non-positive
//! lengths/diameters, disconnected parts, missing supply, duplicate numbers.

use crate::ids::NodeId;
use crate::network::{Network, Pipe};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// Rise above shut-off head (m) below which a pump curve counts as flat.
///
/// Published catalog points are rounded; the smallest real published hump is
/// ~0.05 m, so this only ignores rounding noise.
const PEAK_RISE_TOLERANCE_M: f64 = 1.0e-3;

/// Severity of a validation issue.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Severity {
    /// The problem breaks the calculation; fix it.
    Error,
    /// Suspicious but possibly intentional (e.g. a zero-length `Nullelement`,
    /// (review it).
    Warning,
}

impl fmt::Display for Severity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Severity::Error => write!(f, "error"),
            Severity::Warning => write!(f, "warning"),
        }
    }
}

/// What kind of problem was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum IssueKind {
    /// A referenced element id does not exist (pipe→node, emitter→node, …).
    DanglingRef,
    /// Pipe length is zero or negative.
    NonPositiveLength,
    /// Nominal or internal diameter is zero or negative.
    NonPositiveDiameter,
    /// A connected part of the network has no water supply.
    Disconnected,
    /// The network contains no supply at all.
    NoSupply,
    /// Two elements of the same kind share the same presentation number
    /// (UUID ids themselves are unique by construction — the maps are keyed
    /// by id — so the clash can only be in the user-visible number/label).
    DuplicateNumber,
    /// An emitter references a design area that does not exist in the project.
    UnknownDesignArea,
    /// A design-area member id does not exist in the network.
    UnknownEmitter,
    /// A design-area member is not registered as a member of that area
    /// (membership and back-reference disagree).
    MembershipMismatch,
    /// A numeric value is NaN or infinite.
    NonFinite,
    /// An emitter's K-factor, exponent or minimum pressure is out of range.
    InvalidEmitter,
    /// A supply's pressure/curve is out of range or not finite.
    InvalidSupply,
    /// A pump curve is malformed (point count, flow monotonicity, finiteness).
    InvalidPump,
    /// A pump curve rises from shut-off to a pre-peak maximum. Accepted (the
    /// published curve is faithful); the stable operating range is right of
    /// the peak.
    PumpCurveRise,
}

impl fmt::Display for IssueKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = match self {
            IssueKind::DanglingRef => "dangling reference",
            IssueKind::NonPositiveLength => "non-positive length",
            IssueKind::NonPositiveDiameter => "non-positive diameter",
            IssueKind::Disconnected => "disconnected part",
            IssueKind::NoSupply => "no supply",
            IssueKind::DuplicateNumber => "duplicate number",
            IssueKind::UnknownDesignArea => "unknown design area",
            IssueKind::UnknownEmitter => "unknown emitter",
            IssueKind::MembershipMismatch => "design-area membership mismatch",
            IssueKind::NonFinite => "non-finite value",
            IssueKind::InvalidEmitter => "invalid emitter",
            IssueKind::InvalidSupply => "invalid supply",
            IssueKind::InvalidPump => "invalid pump curve",
            IssueKind::PumpCurveRise => "pump curve with a pre-peak rise",
        };
        f.write_str(s)
    }
}

/// One validation finding.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Issue {
    /// How bad it is.
    pub severity: Severity,
    /// What kind of problem.
    pub kind: IssueKind,
    /// Human-readable description naming the element(s) involved.
    pub message: String,
}

impl Issue {
    /// Convenience constructor for an error.
    pub fn error(kind: IssueKind, message: impl Into<String>) -> Self {
        Self {
            severity: Severity::Error,
            kind,
            message: message.into(),
        }
    }

    /// Convenience constructor for a warning.
    pub fn warning(kind: IssueKind, message: impl Into<String>) -> Self {
        Self {
            severity: Severity::Warning,
            kind,
            message: message.into(),
        }
    }
}

impl fmt::Display for Issue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} [{}]: {}", self.severity, self.kind, self.message)
    }
}

/// Describe a pipe for messages: `number` (role letter, DN…).
fn pipe_desc(pipe: &Pipe) -> String {
    format!(
        "pipe '{}' ({} DN{})",
        pipe.number,
        pipe.role.legacy_letter(),
        pipe.nominal_dn
    )
}

/// Count non-empty presentation numbers; empty numbers are not duplicates of
/// each other (unnumbered elements are legitimate).
fn count_numbers<'a>(numbers: impl Iterator<Item = &'a str>) -> BTreeMap<&'a str, usize> {
    let mut seen: BTreeMap<&'a str, usize> = BTreeMap::new();
    for number in numbers {
        if !number.is_empty() {
            *seen.entry(number).or_insert(0) += 1;
        }
    }
    seen
}

impl Network {
    /// Validate the network graph.
    ///
    /// Checks (all deterministic, `BTreeMap` order):
    /// * dangling references (pipe→node, emitter→node, pump/supply/valve→node),
    /// * zero/negative pipe lengths (zero = warning: `Nullelement` is a legacy
    ///   feature; negative = error) and zero/negative diameters,
    /// * duplicate presentation numbers per element kind,
    /// * the presence of at least one supply ([`IssueKind::NoSupply`]),
    /// * connected components not reachable from any supply ([`IssueKind::Disconnected`]).
    ///
    /// UUID ids cannot collide (the maps are keyed by id); duplicates are
    /// therefore checked on the presentation numbers.
    pub fn validate(&self) -> Vec<Issue> {
        let mut issues = Vec::new();
        self.check_references(&mut issues);
        self.check_measures(&mut issues);
        self.check_emitters(&mut issues);
        self.check_supplies(&mut issues);
        self.check_pumps(&mut issues);
        self.check_duplicate_numbers(&mut issues);
        self.check_supply(&mut issues);
        issues
    }

    fn check_references(&self, issues: &mut Vec<Issue>) {
        for pipe in self.pipes.values() {
            if !self.nodes.contains_key(&pipe.from) {
                issues.push(Issue::error(
                    IssueKind::DanglingRef,
                    format!(
                        "{} references missing start node {}",
                        pipe_desc(pipe),
                        pipe.from
                    ),
                ));
            }
            if !self.nodes.contains_key(&pipe.to) {
                issues.push(Issue::error(
                    IssueKind::DanglingRef,
                    format!(
                        "{} references missing end node {}",
                        pipe_desc(pipe),
                        pipe.to
                    ),
                ));
            }
        }
        for emitter in self.emitters.values() {
            if !self.nodes.contains_key(&emitter.node) {
                issues.push(Issue::error(
                    IssueKind::DanglingRef,
                    format!(
                        "emitter '{}' references missing node {}",
                        emitter.number, emitter.node
                    ),
                ));
            }
        }
        for pump in self.pumps.values() {
            if let Some(node) = pump.node {
                if !self.nodes.contains_key(&node) {
                    issues.push(Issue::error(
                        IssueKind::DanglingRef,
                        format!("pump '{}' references missing node {}", pump.number, node),
                    ));
                }
            }
        }
        for supply in self.supplies.values() {
            if !self.nodes.contains_key(&supply.node) {
                issues.push(Issue::error(
                    IssueKind::DanglingRef,
                    format!(
                        "supply '{}' references missing node {}",
                        supply.number, supply.node
                    ),
                ));
            }
        }
        for valve in self.valves.values() {
            for node in [valve.from, valve.to].into_iter().flatten() {
                if !self.nodes.contains_key(&node) {
                    issues.push(Issue::error(
                        IssueKind::DanglingRef,
                        format!("valve '{}' references missing node {}", valve.number, node),
                    ));
                }
            }
        }
    }

    fn check_measures(&self, issues: &mut Vec<Issue>) {
        for pipe in self.pipes.values() {
            let length_m = pipe.length.m();
            if !length_m.is_finite() {
                issues.push(Issue::error(
                    IssueKind::NonFinite,
                    format!("{} has non-finite length", pipe_desc(pipe)),
                ));
            } else if length_m < 0.0 {
                issues.push(Issue::error(
                    IssueKind::NonPositiveLength,
                    format!("{} has negative length {length_m} m", pipe_desc(pipe)),
                ));
            } else if length_m == 0.0 {
                // Zero-length elements are a legacy modelling device for >2
                // pipes at one node („Nullelement") — flag, don't fail.
                issues.push(Issue::warning(
                    IssueKind::NonPositiveLength,
                    format!(
                        "{} has zero length (Nullelement? LEDGER L-400)",
                        pipe_desc(pipe)
                    ),
                ));
            }
            if pipe.nominal_dn <= 0 {
                issues.push(Issue::error(
                    IssueKind::NonPositiveDiameter,
                    format!(
                        "{} has non-positive DN {}",
                        pipe_desc(pipe),
                        pipe.nominal_dn
                    ),
                ));
            }
            let inner_m = pipe
                .inner_diameter_override
                .unwrap_or(pipe.inner_diameter)
                .m();
            if !inner_m.is_finite() {
                issues.push(Issue::error(
                    IssueKind::NonFinite,
                    format!("{} has non-finite internal diameter", pipe_desc(pipe)),
                ));
            } else if inner_m <= 0.0 {
                issues.push(Issue::error(
                    IssueKind::NonPositiveDiameter,
                    format!(
                        "{} has non-positive internal diameter {} m",
                        pipe_desc(pipe),
                        inner_m
                    ),
                ));
            }
            if !pipe.extra_equivalent_length.m().is_finite() {
                issues.push(Issue::error(
                    IssueKind::NonFinite,
                    format!("{} has non-finite extra equivalent length", pipe_desc(pipe)),
                ));
            }
            if let Some(fittings) = pipe.fittings_length_override {
                if !fittings.m().is_finite() || fittings.m() < 0.0 {
                    issues.push(Issue::error(
                        IssueKind::NonFinite,
                        format!(
                            "{} has invalid element-stored fittings length {} m",
                            pipe_desc(pipe),
                            fittings.m()
                        ),
                    ));
                }
            }
            if let Some(c) = pipe.c_factor {
                if !c.is_finite() || c <= 0.0 {
                    issues.push(Issue::error(
                        IssueKind::NonFinite,
                        format!("{} has invalid C-factor {c}", pipe_desc(pipe)),
                    ));
                }
            }
            if let Some(roughness) = pipe.roughness {
                if !roughness.m().is_finite() || roughness.m() <= 0.0 {
                    issues.push(Issue::error(
                        IssueKind::NonFinite,
                        format!(
                            "{} has invalid roughness {} m",
                            pipe_desc(pipe),
                            roughness.m()
                        ),
                    ));
                }
            }
        }
    }

    /// Emitter checks beyond the dangling-node reference:
    /// K > 0 finite, exponent in `(0, 1]`, minimum pressure finite and > 0.
    fn check_emitters(&self, issues: &mut Vec<Issue>) {
        for emitter in self.emitters.values() {
            let k = emitter.k_factor.si();
            let n = emitter.k_factor.exponent();
            if !k.is_finite() || k <= 0.0 {
                issues.push(Issue::error(
                    IssueKind::InvalidEmitter,
                    format!("emitter '{}' has invalid K-factor (SI) {k}", emitter.number),
                ));
            }
            if !n.is_finite() || n <= 0.0 || n > 1.0 {
                issues.push(Issue::error(
                    IssueKind::InvalidEmitter,
                    format!(
                        "emitter '{}' has discharge exponent {n} outside (0, 1]",
                        emitter.number
                    ),
                ));
            }
            if let Some(minimum) = emitter.min_pressure {
                let pa = minimum.pa();
                if !pa.is_finite() || pa <= 0.0 {
                    issues.push(Issue::error(
                        IssueKind::InvalidEmitter,
                        format!(
                            "emitter '{}' has invalid minimum pressure {} Pa",
                            emitter.number, pa
                        ),
                    ));
                }
            }
            if !emitter.min_flow.m3_s().is_finite() || emitter.min_flow.m3_s() < 0.0 {
                issues.push(Issue::error(
                    IssueKind::InvalidEmitter,
                    format!(
                        "emitter '{}' has invalid minimum flow {} m³/s",
                        emitter.number,
                        emitter.min_flow.m3_s()
                    ),
                ));
            }
            if let Some(connection) = &emitter.connection {
                if !connection.equivalent_length_m.is_finite()
                    || connection.equivalent_length_m < 0.0
                {
                    issues.push(Issue::error(
                        IssueKind::InvalidEmitter,
                        format!(
                            "emitter '{}' has invalid arm-over equivalent length {} m",
                            emitter.number, connection.equivalent_length_m
                        ),
                    ));
                }
                if connection.nominal_dn == 0 {
                    issues.push(Issue::error(
                        IssueKind::InvalidEmitter,
                        format!(
                            "emitter '{}' has an arm-over connection without a nominal DN",
                            emitter.number
                        ),
                    ));
                }
                if !connection.height_m.is_finite() {
                    issues.push(Issue::error(
                        IssueKind::InvalidEmitter,
                        format!(
                            "emitter '{}' has a non-finite arm-over height {} m",
                            emitter.number, connection.height_m
                        ),
                    ));
                }
                if let Some(c) = connection.c_factor {
                    if !c.is_finite() || c <= 0.0 {
                        issues.push(Issue::error(
                            IssueKind::InvalidEmitter,
                            format!(
                                "emitter '{}' has invalid arm-over C-factor {c}",
                                emitter.number
                            ),
                        ));
                    }
                }
            }
        }
    }

    /// Supply checks: every pressure/level/curve value finite.
    fn check_supplies(&self, issues: &mut Vec<Issue>) {
        for supply in self.supplies.values() {
            match &supply.kind {
                crate::network::SupplyKind::FixedPressure(pressure) => {
                    if !pressure.pa().is_finite() {
                        issues.push(Issue::error(
                            IssueKind::InvalidSupply,
                            format!(
                                "supply '{}' has non-finite pressure {} Pa",
                                supply.number,
                                pressure.pa()
                            ),
                        ));
                    }
                }
                crate::network::SupplyKind::Tank { level_m } => {
                    if !level_m.m().is_finite() || level_m.m() < 0.0 {
                        issues.push(Issue::error(
                            IssueKind::InvalidSupply,
                            format!(
                                "supply '{}' has invalid tank level {} m",
                                supply.number,
                                level_m.m()
                            ),
                        ));
                    }
                }
                crate::network::SupplyKind::Curve(points) => {
                    if points.len() < 2 {
                        issues.push(Issue::error(
                            IssueKind::InvalidSupply,
                            format!(
                                "supply '{}' has a {}-point curve (at least 2 required)",
                                supply.number,
                                points.len()
                            ),
                        ));
                    }
                    for (index, point) in points.iter().enumerate() {
                        if !point.flow.m3_s().is_finite() || !point.pressure.pa().is_finite() {
                            issues.push(Issue::error(
                                IssueKind::InvalidSupply,
                                format!(
                                    "supply '{}' curve point {index} is not finite",
                                    supply.number
                                ),
                            ));
                        }
                    }
                }
            }
        }
    }

    /// Pump-curve checks: at least two points, finite values,
    /// strictly increasing flow. A head rise from shut-off to a pre-peak
    /// maximum is **accepted** with a warning: published fire-pump curves
    /// (Grundfos Fire NKF) legitimately rise before their peak;
    /// the calculation warns when the duty point lies left of that peak.
    fn check_pumps(&self, issues: &mut Vec<Issue>) {
        for pump in self.pumps.values() {
            if pump.curve.len() < 2 {
                issues.push(Issue::error(
                    IssueKind::InvalidPump,
                    format!(
                        "pump '{}' has a {}-point curve (at least 2 required)",
                        pump.number,
                        pump.curve.len()
                    ),
                ));
                continue;
            }
            if !pump.speed.is_finite() || pump.speed <= 0.0 {
                issues.push(Issue::error(
                    IssueKind::InvalidPump,
                    format!("pump '{}' has invalid speed {}", pump.number, pump.speed),
                ));
            }
            for (index, point) in pump.curve.iter().enumerate() {
                if !point.flow.m3_s().is_finite() || !point.head_m.m().is_finite() {
                    issues.push(Issue::error(
                        IssueKind::InvalidPump,
                        format!("pump '{}' curve point {index} is not finite", pump.number),
                    ));
                } else if point.flow.m3_s() < 0.0 {
                    // A pump curve starts at Q = 0 or above; a negative flow
                    // point would be silently dropped by PumpCurve sorting.
                    issues.push(Issue::error(
                        IssueKind::InvalidPump,
                        format!(
                            "pump '{}' curve point {index} has negative flow {:.6} m³/s",
                            pump.number,
                            point.flow.m3_s()
                        ),
                    ));
                }
            }
            for (index, pair) in pump.curve.windows(2).enumerate() {
                let (previous, next) = (&pair[0], &pair[1]);
                if next.flow.m3_s() <= previous.flow.m3_s() {
                    issues.push(Issue::error(
                        IssueKind::InvalidPump,
                        format!(
                            "pump '{}' curve flows are not strictly increasing at point {}",
                            pump.number,
                            index + 1
                        ),
                    ));
                }
            }
            // A pre-peak rise is faithful published data, not a
            // malformed curve: accept it and warn which part is unstable.
            let shut_off_m = pump.curve[0].head_m.m();
            let peak = pump
                .curve
                .iter()
                .copied()
                .fold(pump.curve[0], |best, point| {
                    if point.head_m.m() > best.head_m.m() {
                        point
                    } else {
                        best
                    }
                });
            if peak.head_m.m() > shut_off_m + PEAK_RISE_TOLERANCE_M {
                issues.push(Issue::warning(
                    IssueKind::PumpCurveRise,
                    format!(
                        "pump '{}' curve rises from {:.2} m at shut-off to {:.2} m at its \
                         peak ({:.0} l/min); the curve is accepted, but its stable \
                         operating range is right of the peak",
                        pump.number,
                        shut_off_m,
                        peak.head_m.m(),
                        peak.flow.l_min()
                    ),
                ));
            }
        }
    }

    fn check_duplicate_numbers(&self, issues: &mut Vec<Issue>) {
        // Presentation numbers per element kind (UUID ids cannot collide —
        // the maps are keyed by id — so duplicates live only in the numbers).
        // Pipes are keyed by `(Nummer, Unternummer)`: segments of one run share
        // the base number and differ only in the sub-number.
        let mut pipe_numbers: BTreeMap<String, usize> = BTreeMap::new();
        for pipe in self.pipes.values() {
            let number = pipe.number.trim();
            if number.is_empty() {
                continue;
            }
            let sub = pipe.sub_number.trim();
            let key = if sub.is_empty() {
                number.to_string()
            } else {
                format!("{number}-{sub}")
            };
            *pipe_numbers.entry(key).or_insert(0) += 1;
        }
        let kinds: [(&str, BTreeMap<&str, usize>); 5] = [
            (
                "node",
                count_numbers(self.nodes.values().map(|n| n.number.as_str())),
            ),
            (
                "emitter",
                count_numbers(self.emitters.values().map(|e| e.number.as_str())),
            ),
            (
                "pump",
                count_numbers(self.pumps.values().map(|p| p.number.as_str())),
            ),
            (
                "supply",
                count_numbers(self.supplies.values().map(|s| s.number.as_str())),
            ),
            (
                "valve",
                count_numbers(self.valves.values().map(|v| v.number.as_str())),
            ),
        ];
        for (number, count) in pipe_numbers {
            if count > 1 {
                issues.push(Issue::error(
                    IssueKind::DuplicateNumber,
                    format!("{count} pipes share the number '{number}'"),
                ));
            }
        }
        for (what, seen) in kinds {
            for (number, count) in seen {
                if count > 1 {
                    issues.push(Issue::error(
                        IssueKind::DuplicateNumber,
                        format!("{count} {what}s share the number '{number}'"),
                    ));
                }
            }
        }
    }

    fn check_supply(&self, issues: &mut Vec<Issue>) {
        // Which nodes are supply nodes (that actually exist)?
        let supply_nodes: BTreeSet<NodeId> = self
            .supplies
            .values()
            .map(|s| s.node)
            .filter(|n| self.nodes.contains_key(n))
            .collect();

        if supply_nodes.is_empty() {
            // An empty network has nothing to solve; only a non-empty one
            // without a supply is an error.
            if !self.nodes.is_empty() {
                issues.push(Issue::error(
                    IssueKind::NoSupply,
                    "network has no water supply (no Supply element or all supply nodes dangling)",
                ));
            }
            return;
        }

        // Connected components via pipes (both endpoints existing).
        let mut adj: BTreeMap<NodeId, Vec<NodeId>> =
            self.nodes.keys().map(|n| (*n, Vec::new())).collect();
        for pipe in self.pipes.values() {
            if self.nodes.contains_key(&pipe.from) && self.nodes.contains_key(&pipe.to) {
                adj.entry(pipe.from).or_default().push(pipe.to);
                adj.entry(pipe.to).or_default().push(pipe.from);
            }
        }

        let mut visited: BTreeSet<NodeId> = BTreeSet::new();
        for start in self.nodes.keys() {
            if visited.contains(start) {
                continue;
            }
            // BFS over this component.
            let mut component: Vec<NodeId> = Vec::new();
            let mut queue = vec![*start];
            visited.insert(*start);
            while let Some(node) = queue.pop() {
                component.push(node);
                if let Some(neighbors) = adj.get(&node) {
                    for &next in neighbors {
                        if visited.insert(next) {
                            queue.push(next);
                        }
                    }
                }
            }
            let has_supply = component.iter().any(|n| supply_nodes.contains(n));
            if !has_supply {
                let numbers: Vec<String> = component
                    .iter()
                    .take(3)
                    .filter_map(|n| self.nodes.get(n).map(|node| node.number.clone()))
                    .collect();
                issues.push(Issue::error(
                    IssueKind::Disconnected,
                    format!(
                        "part with {} node(s) (e.g. {}) is not connected to any supply",
                        component.len(),
                        numbers.join(", ")
                    ),
                ));
            }
        }
    }
}

impl crate::project::Project {
    /// Validate the project: the network (see [`Network::validate`]) plus
    /// design-area membership consistency.
    pub fn validate(&self) -> Vec<Issue> {
        let mut issues = self.network.validate();

        let design_area_ids: BTreeSet<_> = self.design_areas.iter().map(|a| a.id).collect();

        // Emitter → design area must exist.
        for emitter in self.network.emitters.values() {
            if let Some(area_id) = emitter.design_area {
                if !design_area_ids.contains(&area_id) {
                    issues.push(Issue::error(
                        IssueKind::UnknownDesignArea,
                        format!(
                            "emitter '{}' references unknown design area {area_id}",
                            emitter.number
                        ),
                    ));
                }
            }
        }

        // Design-area members must exist and point back.
        for area in &self.design_areas {
            for member_id in &area.members {
                match self.network.emitters.get(member_id) {
                    None => issues.push(Issue::error(
                        IssueKind::UnknownEmitter,
                        format!(
                            "design area '{}' lists unknown emitter {member_id}",
                            area.number
                        ),
                    )),
                    Some(emitter) => {
                        if emitter.design_area != Some(area.id) {
                            issues.push(Issue::error(
                                IssueKind::MembershipMismatch,
                                format!(
                                    "emitter '{}' is a member of design area '{}' but does not reference it back",
                                    emitter.number, area.number
                                ),
                            ));
                        }
                    }
                }
            }
        }

        issues
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::{EmitterId, NodeId, PipeId, SupplyId};
    use crate::network::{
        CurvePoint, Emitter, EmitterKind, Pipe, PipeRole, Pump, Supply, SupplyKind,
    };
    use crate::units::{Flow, KFactor, Length, Pressure};

    fn ids(n: usize) -> Vec<NodeId> {
        (0..n).map(|_| NodeId::new()).collect()
    }

    /// A healthy 2-pipe line: S1 → N1 → N2, one emitter, one supply.
    fn healthy_network() -> Network {
        let mut net = Network::new();
        let [s, n1, n2] = ids(3)[..] else {
            unreachable!()
        };
        for (i, node) in [s, n1, n2].into_iter().enumerate() {
            net.insert_node(crate::network::Node::new(node, format!("K{}", i + 1)));
        }
        let mut supply = Supply::new(SupplyId::new(), "E0", s);
        supply.kind = SupplyKind::FixedPressure(Pressure::from_bar(6.0));
        net.insert_supply(supply);

        for (i, (from, to)) in [(s, n1), (n1, n2)].into_iter().enumerate() {
            let mut pipe = Pipe::new(
                PipeId::new(),
                format!("R{}", i + 1),
                from,
                to,
                PipeRole::Strangrohr,
            );
            pipe.nominal_dn = 50;
            pipe.inner_diameter = Length::from_mm(56.0);
            pipe.length = Length::from_m(4.0 + i as f64);
            net.insert_pipe(pipe);
        }
        let mut emitter = Emitter::new(EmitterId::new(), "S1", EmitterKind::Sprinkler, n2);
        emitter.min_flow = Flow::zero();
        net.insert_emitter(emitter);
        net
    }

    #[test]
    fn healthy_network_has_no_issues() {
        let issues = healthy_network().validate();
        assert!(issues.is_empty(), "unexpected issues: {issues:#?}");
    }

    #[test]
    fn dangling_pipe_node_is_error() {
        let mut net = healthy_network();
        let ghost = NodeId::new();
        let pipe = net.pipes.values_mut().next().expect("pipe");
        pipe.to = ghost;
        let issues = net.validate();
        assert!(issues
            .iter()
            .any(|i| i.kind == IssueKind::DanglingRef && i.severity == Severity::Error));
    }

    #[test]
    fn dangling_emitter_node_is_error() {
        let mut net = healthy_network();
        let emitter = net.emitters.values_mut().next().expect("emitter");
        emitter.node = NodeId::new();
        let issues = net.validate();
        assert!(issues.iter().any(|i| i.kind == IssueKind::DanglingRef));
    }

    #[test]
    fn zero_length_is_warning_negative_is_error() {
        let mut net = healthy_network();
        {
            let pipe = net.pipes.values_mut().next().expect("pipe");
            pipe.length = Length::zero();
        }
        let issues = net.validate();
        let zero = issues
            .iter()
            .find(|i| i.kind == IssueKind::NonPositiveLength)
            .expect("zero-length issue");
        assert_eq!(zero.severity, Severity::Warning);

        {
            let pipe = net.pipes.values_mut().next().expect("pipe");
            pipe.length = Length::from_m(-3.0);
        }
        let issues = net.validate();
        let neg = issues
            .iter()
            .find(|i| i.kind == IssueKind::NonPositiveLength)
            .expect("negative-length issue");
        assert_eq!(neg.severity, Severity::Error);
    }

    #[test]
    fn non_positive_diameter_is_error() {
        let mut net = healthy_network();
        {
            let pipe = net.pipes.values_mut().next().expect("pipe");
            pipe.nominal_dn = 0;
            pipe.inner_diameter = Length::zero();
        }
        let issues = net.validate();
        let dn_issues: Vec<_> = issues
            .iter()
            .filter(|i| i.kind == IssueKind::NonPositiveDiameter)
            .collect();
        // DN 0 and ID 0 on the same pipe → two findings.
        assert_eq!(dn_issues.len(), 2);
        assert!(dn_issues.iter().all(|i| i.severity == Severity::Error));
    }

    #[test]
    fn missing_supply_is_error() {
        let mut net = healthy_network();
        net.supplies.clear();
        let issues = net.validate();
        assert!(issues.iter().any(|i| i.kind == IssueKind::NoSupply));
    }

    #[test]
    fn empty_network_reports_nothing() {
        let net = Network::new();
        assert!(net.validate().is_empty());
    }

    #[test]
    fn disconnected_component_is_error() {
        let mut net = healthy_network();
        // Add an island: two connected pipes with no path to the supply.
        let [a, b] = ids(2)[..] else { unreachable!() };
        for (i, (from, to)) in [(a, b), (b, a)].into_iter().enumerate() {
            let mut pipe = Pipe::new(
                PipeId::new(),
                format!("Z{}", i + 1),
                from,
                to,
                PipeRole::Zuleitung,
            );
            pipe.nominal_dn = 40;
            pipe.inner_diameter = Length::from_mm(40.0);
            pipe.length = Length::from_m(2.0);
            net.insert_pipe(pipe);
        }
        net.insert_node(crate::network::Node::new(a, "I1"));
        net.insert_node(crate::network::Node::new(b, "I2"));

        let issues = net.validate();
        let disconnected: Vec<_> = issues
            .iter()
            .filter(|i| i.kind == IssueKind::Disconnected)
            .collect();
        assert_eq!(disconnected.len(), 1, "{issues:#?}");
        assert_eq!(disconnected[0].severity, Severity::Error);
    }

    #[test]
    fn duplicate_numbers_are_error() {
        let mut net = healthy_network();
        let pipe = net.pipes.values_mut().next().expect("pipe");
        pipe.number = "R1".to_string();
        // Renumber the second pipe to the same number.
        let second = net.pipes.values().nth(1).expect("pipe2");
        let mut clone = second.clone();
        clone.number = "R1".to_string();
        net.insert_pipe(clone);

        let issues = net.validate();
        assert!(issues
            .iter()
            .any(|i| i.kind == IssueKind::DuplicateNumber && i.severity == Severity::Error));
    }

    #[test]
    fn project_design_area_membership_checks() {
        use crate::ids::DesignAreaId;
        use crate::project::{DesignArea, Project};

        let mut project = Project::new();
        let [s, n] = ids(2)[..] else { unreachable!() };
        project
            .network
            .insert_node(crate::network::Node::new(s, "S1"));
        project
            .network
            .insert_node(crate::network::Node::new(n, "N1"));

        // Emitter references a design area that doesn't exist.
        let mut emitter = Emitter::new(EmitterId::new(), "SP1", EmitterKind::Sprinkler, n);
        emitter.design_area = Some(DesignAreaId::new());
        project.network.insert_emitter(emitter.clone());

        let issues = project.validate();
        assert!(issues
            .iter()
            .any(|i| i.kind == IssueKind::UnknownDesignArea));

        // Fix by adding the area with a dangling member → UnknownEmitter.
        let mut area = DesignArea::new(DesignAreaId::new(), "S1", 10.0, 260.0);
        emitter.design_area = Some(area.id);
        project.network.insert_emitter(emitter);
        area.members.push(EmitterId::new()); // not in the network
        project.design_areas.push(area);

        let issues = project.validate();
        assert!(issues.iter().any(|i| i.kind == IssueKind::UnknownEmitter));
    }

    #[test]
    fn non_finite_pipe_values_are_errors() {
        // NaN used to pass every `<`/`>` comparison.
        let mut net = healthy_network();
        net.pipes.values_mut().next().expect("pipe").length = Length::from_m(f64::NAN);
        let issues = net.validate();
        assert!(issues
            .iter()
            .any(|i| i.kind == IssueKind::NonFinite && i.severity == Severity::Error));
    }

    #[test]
    fn emitter_measures_are_validated() {
        let mut net = healthy_network();
        {
            let emitter = net.emitters.values_mut().next().expect("emitter");
            emitter.k_factor = KFactor::from_l_min_bar(f64::NAN, 0.5);
            emitter.min_pressure = Some(Pressure::from_pa(f64::NAN));
        }
        {
            let mut second = Emitter::new(
                EmitterId::new(),
                "S2",
                EmitterKind::Sprinkler,
                NodeId::new(),
            );
            second.k_factor = KFactor::from_l_min_bar(80.0, 1.5);
            net.insert_emitter(second);
        }
        let issues = net.validate();
        let invalid: Vec<_> = issues
            .iter()
            .filter(|i| i.kind == IssueKind::InvalidEmitter)
            .collect();
        assert!(invalid.len() >= 3, "{issues:#?}");
        assert!(invalid.iter().all(|i| i.severity == Severity::Error));
    }

    #[test]
    fn supply_measures_are_validated() {
        let mut net = healthy_network();
        net.supplies.values_mut().next().expect("supply").kind =
            SupplyKind::FixedPressure(Pressure::from_pa(f64::INFINITY));
        let issues = net.validate();
        assert!(issues.iter().any(|i| i.kind == IssueKind::InvalidSupply));

        let mut net = healthy_network();
        net.supplies.values_mut().next().expect("supply").kind = SupplyKind::Tank {
            level_m: Length::from_m(-1.0),
        };
        assert!(net
            .validate()
            .iter()
            .any(|i| i.kind == IssueKind::InvalidSupply));

        let mut net = healthy_network();
        net.supplies.values_mut().next().expect("supply").kind = SupplyKind::Curve(vec![]);
        assert!(net
            .validate()
            .iter()
            .any(|i| i.kind == IssueKind::InvalidSupply));
    }

    #[test]
    fn pump_curves_are_validated() {
        let node = healthy_network()
            .nodes
            .keys()
            .next()
            .copied()
            .expect("node");
        let mut pump = Pump::new(crate::ids::PumpId::new(), "P1");
        pump.node = Some(node);
        pump.curve = vec![CurvePoint {
            flow: Flow::zero(),
            head_m: Length::from_m(5.0),
        }];
        let mut net = healthy_network();
        net.insert_pump(pump.clone());
        assert!(net
            .validate()
            .iter()
            .any(|i| i.kind == IssueKind::InvalidPump));

        // Non-increasing flow is an error; a pre-peak head rise is accepted
        // with a warning (published Grundfos Fire NKF curves).
        pump.curve = vec![
            CurvePoint {
                flow: Flow::zero(),
                head_m: Length::from_m(5.0),
            },
            CurvePoint {
                flow: Flow::from_m3_s(0.001),
                head_m: Length::from_m(6.0),
            },
            CurvePoint {
                flow: Flow::from_m3_s(0.0005),
                head_m: Length::from_m(4.0),
            },
        ];
        let mut net = healthy_network();
        net.insert_pump(pump);
        let issues = net.validate();
        let invalid: Vec<_> = issues
            .iter()
            .filter(|i| i.kind == IssueKind::InvalidPump)
            .collect();
        assert_eq!(invalid.len(), 1, "{issues:#?}");
        assert_eq!(invalid[0].severity, Severity::Error);
        let rises: Vec<_> = issues
            .iter()
            .filter(|i| i.kind == IssueKind::PumpCurveRise)
            .collect();
        assert_eq!(rises.len(), 1, "{issues:#?}");
        assert_eq!(rises[0].severity, Severity::Warning);
    }

    #[test]
    fn published_pump_curve_with_a_pre_peak_rise_is_accepted() {
        let node = healthy_network()
            .nodes
            .keys()
            .next()
            .copied()
            .expect("node");
        let mut pump = Pump::new(crate::ids::PumpId::new(), "NKF 150-400");
        pump.node = Some(node);
        // Grundfos Fire NKF 150-400 ø410 mm, record 108: 60.8 m at shut-off,
        // 61.8 m at the 3333 l/min peak, then falling.
        pump.curve = [(0.0, 60.8), (3333.0, 61.8), (9167.0, 51.7)]
            .iter()
            .map(|(flow, head)| CurvePoint {
                flow: Flow::from_l_min(*flow),
                head_m: Length::from_m(*head),
            })
            .collect();
        let mut net = healthy_network();
        net.insert_pump(pump);
        let issues = net.validate();
        assert!(
            !issues
                .iter()
                .any(|i| i.kind == IssueKind::InvalidPump && i.severity == Severity::Error),
            "a faithful published hump must not be rejected: {issues:#?}"
        );
        let warning = issues
            .iter()
            .find(|i| i.kind == IssueKind::PumpCurveRise)
            .expect("pre-peak rise warning");
        assert_eq!(warning.severity, Severity::Warning);
        assert!(warning.message.contains("stable operating range"));
    }
}
