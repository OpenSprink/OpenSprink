//! Check digest for `SPRI_CHECK` / `SPRI_CALC`.
//!
//! The calculation validates the drawing before it solves and refuses to
//! calculate on a hard error. This module is the one place that turns the
//! gathered model plus the existing topology and network validation into that
//! digest; the command line prints it and the dock panel shows the same status
//! ([`crate::panel::CheckStatus`]).
//!
//! Nothing here solves or writes: it only reads [`crate::calc::Gathered`].

use crate::i18n::{t, tf};
use ocs_plugin_api::host::HostApi;
use spri_geom::{EntityMap, FittingSummary, TopoCode, TopoIssue};
use spri_model::{EmitterKind, Project, Severity};

/// Element counts of the gathered network (the digest's first line).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counts {
    /// Hydraulic pipes.
    pub pipes: usize,
    /// Sprinklers (`EmitterKind::Sprinkler`).
    pub sprinklers: usize,
    /// Hydrants (`EmitterKind::Hydrant`).
    pub hydrants: usize,
    /// Pumps/valves/other inline elements.
    pub valves: usize,
    /// Supply/feeding points.
    pub supplies: usize,
    /// Network nodes.
    pub nodes: usize,
}

/// The validation digest printed before solving.
#[derive(Debug, Clone, Default)]
pub struct CheckDigest {
    /// Element counts.
    pub counts: Counts,
    /// Fatal findings (topology + model validation), already formatted with
    /// the validation message intent.
    pub errors: Vec<String>,
    /// Non-fatal findings (topology + model validation).
    pub warnings: Vec<String>,
    /// Automatic fitting counts (the same figures `SPRI_CHECK` prints).
    pub fittings: FittingSummary,
}

impl CheckDigest {
    /// Panel status built from this digest (one source for panel and command
    /// line).
    pub fn status(&self) -> crate::panel::CheckStatus {
        crate::panel::CheckStatus {
            errors: self.errors.len(),
            warnings: self.warnings.len(),
            lines: self.errors.clone(),
        }
    }
}

/// Build the digest from a gathered project and its topology issues.
pub(crate) fn build(gathered: &crate::calc::Gathered) -> CheckDigest {
    let project = &gathered.project;
    let network = &project.network;
    let counts = Counts {
        pipes: network.pipes.len(),
        sprinklers: network
            .emitters
            .values()
            .filter(|emitter| emitter.kind == EmitterKind::Sprinkler)
            .count(),
        hydrants: network
            .emitters
            .values()
            .filter(|emitter| emitter.kind == EmitterKind::Hydrant)
            .count(),
        valves: network.valves.len() + network.pumps.len(),
        supplies: network.supplies.len(),
        nodes: network.nodes.len(),
    };

    let mut errors = Vec::new();
    let mut warnings = Vec::new();
    for issue in &gathered.issues {
        let message = match display_message(issue, project, &gathered.entity_map) {
            Some(intent) => format!("{intent} [{}]", issue.code),
            None => format!("{} [{}] {}", issue.code, issue.severity, issue.message),
        };
        if issue.severity == Severity::Error {
            errors.push(message);
        } else {
            warnings.push(message);
        }
    }
    // The topology pass already names every disconnected component (TOP-004)
    // and a missing supply (TOP-002) with its element and position. The model
    // validation repeats the same finding per component; printing both doubled
    // the error count and the second copy dropped the element/position.
    let topology_no_supply = gathered
        .issues
        .iter()
        .any(|issue| issue.code == TopoCode::NoSupply);
    let topology_disconnected = gathered
        .issues
        .iter()
        .any(|issue| issue.code == TopoCode::ComponentNotConnected);
    for issue in network.validate() {
        let message = match issue.kind {
            spri_model::validation::IssueKind::NoSupply if topology_no_supply => continue,
            spri_model::validation::IssueKind::Disconnected if topology_disconnected => continue,
            spri_model::validation::IssueKind::NoSupply => t("check.no_supply").to_string(),
            _ => format!(
                "SPRI-VAL-{:?} [{}] {}",
                issue.kind, issue.severity, issue.message
            ),
        };
        if issue.severity == Severity::Error {
            errors.push(message);
        } else {
            warnings.push(message);
        }
    }
    // Duplicate and non-integer
    // `(Nummer, Unternummer)` labels are model-integrity warnings.
    for duplicate in network.duplicate_pipe_sub_numbers() {
        warnings.push(tf(
            "check.duplicate_pipe_sub_number",
            &[
                ("number", &duplicate.number),
                ("sub_number", &duplicate.sub_number),
            ],
        ));
    }
    for (_, number, sub_number) in network.non_integer_pipe_sub_numbers() {
        warnings.push(tf(
            "check.pipe_sub_number_not_integer",
            &[("number", &number), ("sub_number", &sub_number)],
        ));
    }

    CheckDigest {
        counts,
        errors,
        warnings,
        // The counts the calculation used: the project's fitting convention,
        // never the drawing default.
        fittings: spri_geom::applied_summary_with_options(
            network,
            crate::calc::fitting_options(project),
        ),
    }
}

/// Print the digest: counts, fatal findings (as errors) and the warning count.
pub fn print(host: &mut dyn HostApi, digest: &CheckDigest) {
    host.push_info(&tf(
        "check.digest",
        &[
            ("pipes", &digest.counts.pipes),
            ("sprinklers", &digest.counts.sprinklers),
            ("hydrants", &digest.counts.hydrants),
            ("valves", &digest.counts.valves),
            ("supplies", &digest.counts.supplies),
            ("nodes", &digest.counts.nodes),
            (
                "fittings",
                &(digest.fittings.elbows_90
                    + digest.fittings.elbows_45
                    + digest.fittings.tees
                    + digest.fittings.crosses),
            ),
        ],
    ));
    for message in &digest.errors {
        host.push_error(message);
    }
    if !digest.warnings.is_empty() {
        host.push_info(&tf(
            "check.warning_count",
            &[("count", &digest.warnings.len())],
        ));
        for message in digest.warnings.iter().take(8) {
            host.push_info(&format!("  • {message}"));
        }
        if digest.warnings.len() > 8 {
            host.push_info(&tf(
                "panel.more_see_results",
                &[("value", &(digest.warnings.len() - 8))],
            ));
        }
    }
}

/// The validation message intent for a topology code, when it has one.
fn display_message(issue: &TopoIssue, project: &Project, entity_map: &EntityMap) -> Option<String> {
    match issue.code {
        TopoCode::NoSupply => Some(t("check.no_supply").to_string()),
        TopoCode::ComponentNotConnected => {
            // The whole part is selected; say how big it is, so removing the one
            // pipe named does not look like the fix (each check then named the
            // next pipe of the same part, Dec 2026).
            let pipes = issue
                .entities
                .iter()
                .filter(|handle| entity_map.pipes_of_entity.contains_key(handle))
                .count();
            let sprinklers = issue
                .entities
                .iter()
                .filter(|handle| entity_map.emitter_of_entity.contains_key(handle))
                .count();
            let part = tf(
                "check.component_part",
                &[
                    ("pipes", &pipes.to_string()),
                    ("sprinklers", &sprinklers.to_string()),
                ],
            );
            let gap = issue.gap.map(|(part, supplied)| {
                let distance = ((part[0] - supplied[0]).powi(2)
                    + (part[1] - supplied[1]).powi(2)
                    + (part[2] - supplied[2]).powi(2))
                .sqrt();
                let at = |p: [f64; 3]| format!("{:.3}, {:.3}, {:.3}", p[0], p[1], p[2]);
                tf(
                    "check.component_gap",
                    &[
                        ("distance", &format!("{:.0}", distance * 1000.0)),
                        ("part", &at(part)),
                        ("supplied", &at(supplied)),
                    ],
                )
            });
            let (x, y) = issue
                .point
                .map(|point| (format!("{:.3}", point[0]), format!("{:.3}", point[1])))
                .unwrap_or_else(|| ("?".to_string(), "?".to_string()));
            let text = if let Some((number, handle)) = first_pipe(issue, project, entity_map) {
                if number.trim().is_empty() {
                    Some(tf(
                        "check.component_not_linked_pipe_unnumbered",
                        &[
                            ("part", &part),
                            ("handle", &format!("{handle}")),
                            ("x", &x),
                            ("y", &y),
                        ],
                    ))
                } else {
                    Some(tf(
                        "check.component_not_linked_pipe",
                        &[
                            ("part", &part),
                            ("number", &number),
                            ("handle", &format!("{handle}")),
                            ("x", &x),
                            ("y", &y),
                        ],
                    ))
                }
            } else if let Some((number, handle)) = first_emitter(issue, project, entity_map) {
                Some(tf(
                    "check.component_not_linked_sprinkler",
                    &[
                        ("part", &part),
                        ("number", &number),
                        ("handle", &format!("{handle}")),
                        ("x", &x),
                        ("y", &y),
                    ],
                ))
            } else {
                Some(issue.message.clone())
            };
            text.map(|text| match gap {
                Some(gap) => format!("{text}. {gap}"),
                None => text,
            })
        }
        TopoCode::CrossingWithoutFitting => {
            let first = first_pipe(issue, project, entity_map);
            let mut second = None;
            for handle in &issue.entities {
                if first
                    .as_ref()
                    .is_some_and(|(_, first_handle)| *first_handle == *handle)
                {
                    continue;
                }
                if let Some(found) = pipe_number_and_handle(*handle, project, entity_map) {
                    second = Some(found);
                    break;
                }
            }
            match (first, second, issue.point) {
                (Some((first, first_handle)), Some((second, second_handle)), Some([x, y, _])) => {
                    Some(tf(
                        "check.crossing_without_fitting",
                        &[
                            ("first", &first),
                            ("first_handle", &format!("{first_handle}")),
                            ("second", &second),
                            ("second_handle", &format!("{second_handle}")),
                            ("x", &format!("{x:.3}")),
                            ("y", &format!("{y:.3}")),
                        ],
                    ))
                }
                _ => Some(issue.message.clone()),
            }
        }
        TopoCode::TwoSupplies => {
            let (node, supplies) = supplies_at(issue, project, entity_map);
            Some(tf(
                "check.two_supplies",
                &[("node", &node), ("supplies", &supplies)],
            ))
        }
        TopoCode::SprinklerNotOnPipe => Some(tf(
            "check.sprinkler_not_linked",
            &[(
                "number",
                &emitter_number(issue, project, entity_map).unwrap_or_else(|| "?".to_string()),
            )],
        )),
        TopoCode::PipeEndNotConnected | TopoCode::DeadEndPipe => {
            let text = tf(
                "check.start_node_never_end",
                &[(
                    "number",
                    &start_node_number(issue, project, entity_map)
                        .unwrap_or_else(|| "?".to_string()),
                )],
            );
            // Say where: the node number alone does not show which pipe end is open.
            Some(match issue.point {
                Some([x, y, z]) => tf(
                    "check.at_point",
                    &[
                        ("text", &text),
                        ("x", &format!("{x:.3}")),
                        ("y", &format!("{y:.3}")),
                        ("z", &format!("{z:.3}")),
                    ],
                ),
                None => text,
            })
        }
        _ => None,
    }
}

/// Presentation number of the emitter behind a topology finding.
fn emitter_number(issue: &TopoIssue, project: &Project, entity_map: &EntityMap) -> Option<String> {
    for handle in &issue.entities {
        let id = entity_map.emitter_of_entity.get(handle)?;
        if let Some(emitter) = project.network.emitters.get(id) {
            return Some(if emitter.number.is_empty() {
                emitter.label.clone()
            } else {
                emitter.number.clone()
            });
        }
    }
    None
}

/// First pipe number and source handle behind a topology finding.
fn first_pipe(
    issue: &TopoIssue,
    project: &Project,
    entity_map: &EntityMap,
) -> Option<(String, u64)> {
    issue
        .entities
        .iter()
        .find_map(|handle| pipe_number_and_handle(*handle, project, entity_map))
}

/// Pipe presentation number for one source handle (empty when unnumbered).
fn pipe_number_and_handle(
    handle: u64,
    project: &Project,
    entity_map: &EntityMap,
) -> Option<(String, u64)> {
    let pipe = entity_map
        .pipes_of_entity
        .get(&handle)?
        .first()
        .and_then(|id| project.network.pipes.get(id))?;
    Some((pipe.number.clone(), handle))
}

/// First emitter number and handle behind a topology finding.
fn first_emitter(
    issue: &TopoIssue,
    project: &Project,
    entity_map: &EntityMap,
) -> Option<(String, u64)> {
    for handle in &issue.entities {
        let Some(id) = entity_map.emitter_of_entity.get(handle) else {
            continue;
        };
        let Some(emitter) = project.network.emitters.get(id) else {
            continue;
        };
        let number = if emitter.number.trim().is_empty() {
            emitter.label.clone()
        } else {
            emitter.number.clone()
        };
        return Some((number, *handle));
    }
    None
}

/// Node number and supply list for a `TwoSupplies` finding.
fn supplies_at(issue: &TopoIssue, project: &Project, entity_map: &EntityMap) -> (String, String) {
    let mut node = "?".to_string();
    let mut names = Vec::new();
    for handle in &issue.entities {
        let Some(id) = entity_map.supply_of_entity.get(handle) else {
            continue;
        };
        let Some(supply) = project.network.supplies.get(id) else {
            continue;
        };
        if node == "?" {
            if let Some(found) = project.network.nodes.get(&supply.node) {
                node = found.number.clone();
            }
        }
        let number = if supply.number.trim().is_empty() {
            "?".to_string()
        } else {
            supply.number.clone()
        };
        names.push(tf(
            "check.supply_with_handle",
            &[("number", &number), ("handle", &format!("{handle}"))],
        ));
    }
    (node, names.join(", "))
}

/// Presentation number of the node at the start of the offending pipe.
fn start_node_number(
    issue: &TopoIssue,
    project: &Project,
    entity_map: &EntityMap,
) -> Option<String> {
    for handle in &issue.entities {
        let Some(pipes) = entity_map.pipes_of_entity.get(handle) else {
            continue;
        };
        let Some(pipe_id) = pipes.first() else {
            continue;
        };
        let pipe = project.network.pipes.get(pipe_id)?;
        if let Some(node) = project.network.nodes.get(&pipe.from) {
            return Some(node.number.clone());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use spri_geom::TopoIssue;
    use spri_model::Severity;

    fn issue(code: TopoCode) -> TopoIssue {
        TopoIssue::from_code(code, Vec::new(), None)
    }

    #[test]
    fn hard_codes_carry_a_readable_message() {
        let project = Project::new();
        let map = EntityMap::default();
        assert_eq!(
            display_message(&issue(TopoCode::NoSupply), &project, &map).as_deref(),
            Some(crate::i18n::t("check.no_supply"))
        );
        assert_eq!(
            display_message(&issue(TopoCode::ComponentNotConnected), &project, &map).as_deref(),
            Some("Part of the network not connected to the water supply"),
            "without an element the builder's own message is kept"
        );
        let sprinkler =
            display_message(&issue(TopoCode::SprinklerNotOnPipe), &project, &map).expect("intent");
        assert!(sprinkler.contains("Sprinkler"), "{sprinkler}");
        assert!(sprinkler.contains("not connected"), "{sprinkler}");
        let node = display_message(&issue(TopoCode::DeadEndPipe), &project, &map).expect("intent");
        assert!(node.contains("dead end"), "{node}");
        assert_eq!(
            issue(TopoCode::NoSupply).severity,
            Severity::Error,
            "no supply is fatal"
        );
    }

    #[test]
    fn disconnected_component_is_named_once_with_pipe_and_position() {
        use spri_model::network::{Node, Pipe, Supply};
        use spri_model::units::Length;
        use spri_model::{NodeId, PipeId, PipeRole, SupplyId, SupplyKind};

        let mut project = Project::new();
        let [a, b, c, d] = [NodeId::new(), NodeId::new(), NodeId::new(), NodeId::new()];
        for (id, number, position) in [
            (a, "N1", [0.0, 0.0, 0.0]),
            (b, "N2", [1.0, 0.0, 0.0]),
            (c, "N9", [10.0, 0.0, 0.0]),
            (d, "N10", [11.0, 0.0, 0.0]),
        ] {
            let mut node = Node::new(id, number);
            node.position = Some(position);
            project.network.insert_node(node);
        }
        let mut supply = Supply::new(SupplyId::new(), "E0", a);
        supply.kind = SupplyKind::FixedPressure(spri_model::units::Pressure::from_bar(4.0));
        project.network.insert_supply(supply);

        let mut first = Pipe::new(PipeId::new(), "R1", a, b, PipeRole::Strangrohr);
        first.length = Length::from_m(1.0);
        first.nominal_dn = 50;
        first.inner_diameter = Length::from_mm(50.0);
        let first_id = first.id;
        project.network.insert_pipe(first);
        let mut second = Pipe::new(PipeId::new(), "R2", c, d, PipeRole::Strangrohr);
        second.length = Length::from_m(1.0);
        second.nominal_dn = 50;
        second.inner_diameter = Length::from_mm(50.0);
        let second_id = second.id;
        project.network.insert_pipe(second);

        let mut map = EntityMap::default();
        map.pipe_entity.insert(first_id, 101);
        map.pipe_entity.insert(second_id, 202);
        map.pipes_of_entity.insert(101, vec![first_id]);
        map.pipes_of_entity.insert(202, vec![second_id]);

        let gathered = crate::calc::Gathered {
            project,
            entity_map: map,
            issues: vec![TopoIssue::new(
                TopoCode::ComponentNotConnected,
                vec![202],
                Some([10.0, 0.0, 0.0]),
                "Part of the network not connected to the water supply (component with 2 node(s))",
            )],
            inactive_emitters: std::collections::BTreeSet::new(),
        };
        let digest = build(&gathered);
        assert_eq!(
            digest.errors.len(),
            1,
            "one component must be reported once, not again by model validation: {:?}",
            digest.errors
        );
        let error = &digest.errors[0];
        assert!(error.contains("R2"), "{error}");
        assert!(error.contains("handle 202"), "{error}");
        assert!(error.contains("10.000"), "{error}");
        assert!(error.contains("not connected to a water supply"), "{error}");
        assert!(
            !error.contains("Water supply is missing or not connected to a node"),
            "the misleading no-supply wording must be gone: {error}"
        );
    }

    #[test]
    fn crossing_message_names_both_pipes_and_the_point() {
        use spri_model::network::{Node, Pipe};
        use spri_model::units::Length;
        use spri_model::{NodeId, PipeId, PipeRole};

        let mut project = Project::new();
        let [a, b, c, d] = [NodeId::new(), NodeId::new(), NodeId::new(), NodeId::new()];
        for (id, number, position) in [
            (a, "N1", [0.0, 0.0, 0.0]),
            (b, "N2", [10.0, 0.0, 0.0]),
            (c, "N3", [5.0, -5.0, 0.0]),
            (d, "N4", [5.0, 5.0, 0.0]),
        ] {
            let mut node = Node::new(id, number);
            node.position = Some(position);
            project.network.insert_node(node);
        }
        let mut main = Pipe::new(PipeId::new(), "V3.1", a, b, PipeRole::Verteilerleitung);
        main.length = Length::from_m(10.0);
        main.nominal_dn = 100;
        let main_id = main.id;
        project.network.insert_pipe(main);
        let mut branch = Pipe::new(PipeId::new(), "R9.9", c, d, PipeRole::Strangrohr);
        branch.length = Length::from_m(10.0);
        branch.nominal_dn = 80;
        let branch_id = branch.id;
        project.network.insert_pipe(branch);

        let mut map = EntityMap::default();
        map.pipe_entity.insert(main_id, 11);
        map.pipe_entity.insert(branch_id, 22);
        map.pipes_of_entity.insert(11, vec![main_id]);
        map.pipes_of_entity.insert(22, vec![branch_id]);

        let message = display_message(
            &TopoIssue::new(
                TopoCode::CrossingWithoutFitting,
                vec![11, 22],
                Some([5.0, 0.0, 0.0]),
                "Crossing without fitting at (5.000, 0.000)",
            ),
            &project,
            &map,
        )
        .expect("crossing intent");
        for expected in [
            "V3.1",
            "handle 11",
            "R9.9",
            "handle 22",
            "5.000",
            "0.000",
            "tee",
        ] {
            assert!(
                message.contains(expected),
                "missing {expected:?} in {message}"
            );
        }
    }

    #[test]
    fn two_supplies_message_names_the_node_and_both_symbols() {
        use spri_model::network::{Node, Supply};
        use spri_model::{NodeId, SupplyId, SupplyKind};

        let mut project = Project::new();
        let node = NodeId::new();
        let mut node_value = Node::new(node, "N1");
        node_value.position = Some([0.0, 0.0, 0.0]);
        project.network.insert_node(node_value);
        let mut map = EntityMap::default();
        for (handle, number) in [(31_u64, "E1"), (32, "E2")] {
            let id = SupplyId::new();
            let mut supply = Supply::new(id, number, node);
            supply.kind = SupplyKind::FixedPressure(spri_model::units::Pressure::from_bar(4.0));
            project.network.insert_supply(supply);
            map.supply_entity.insert(id, handle);
            map.supply_of_entity.insert(handle, id);
        }
        let message = display_message(
            &TopoIssue::new(
                TopoCode::TwoSupplies,
                vec![31, 32],
                Some([0.0, 0.0, 0.0]),
                "Two water supplies on node 'N1': E1, E2",
            ),
            &project,
            &map,
        )
        .expect("two-supply intent");
        for expected in [
            "N1",
            "E1",
            "handle 31",
            "E2",
            "handle 32",
            "one supply per node",
        ] {
            assert!(
                message.contains(expected),
                "missing {expected:?} in {message}"
            );
        }
    }

    #[test]
    fn duplicate_sub_numbers_are_a_check_warning() {
        use spri_model::network::{Node, Pipe, Supply};
        use spri_model::{NodeId, PipeId, PipeRole, SupplyId, SupplyKind};

        let mut project = Project::new();
        let feed = NodeId::new();
        let middle = NodeId::new();
        let leaf = NodeId::new();
        for (id, number) in [(feed, "1"), (middle, "2"), (leaf, "3")] {
            project.network.insert_node(Node::new(id, number));
        }
        let mut supply = Supply::new(SupplyId::new(), "E0", feed);
        supply.kind = SupplyKind::FixedPressure(spri_model::units::Pressure::from_bar(4.0));
        project.network.insert_supply(supply);
        for (from, to, number) in [(feed, middle, "R 12"), (middle, leaf, "R 12")] {
            let mut pipe = Pipe::new(PipeId::new(), number, from, to, PipeRole::Strangrohr);
            pipe.sub_number = "1".to_string();
            project.network.insert_pipe(pipe);
        }
        let gathered = crate::calc::Gathered {
            project,
            entity_map: EntityMap::default(),
            issues: Vec::new(),
            inactive_emitters: std::collections::BTreeSet::new(),
        };
        let digest = build(&gathered);
        assert!(
            digest
                .warnings
                .iter()
                .any(|warning| warning.contains("R 12-1")),
            "missing duplicate warning in {:?}",
            digest.warnings
        );
    }

    #[test]
    fn check_summary_counts_with_the_project_fitting_convention() {
        // A 45° offset is two 45° bends under the NFPA
        // standard convention but no fitting under the right-angle rule.
        // SPRI_CHECK must print the project's counts.
        use spri_model::network::{Node, Pipe, PipeRole};
        use spri_model::units::Length;
        use spri_model::{NodeId, PipeId};

        let mut project = Project::new();
        let a = NodeId::new();
        let b = NodeId::new();
        let c = NodeId::new();
        for (id, number, position) in [
            (a, "1", [0.0, 0.0, 0.0]),
            (b, "2", [10.0, 0.0, 0.0]),
            (c, "3", [13.0, 3.0, 0.0]),
        ] {
            let mut node = Node::new(id, number);
            node.position = Some(position);
            project.network.insert_node(node);
        }
        let mut first = Pipe::new(PipeId::new(), "R 1-2", a, b, PipeRole::Strangrohr);
        first.nominal_dn = 50;
        first.length = Length::from_m(10.0);
        project.network.insert_pipe(first);
        let mut second = Pipe::new(PipeId::new(), "R 2-3", b, c, PipeRole::Strangrohr);
        second.nominal_dn = 50;
        second.length = Length::from_m(4.0);
        project.network.insert_pipe(second);
        project.legacy.insert(
            crate::setup::SETTINGS_KEY.to_string(),
            serde_json::to_value(crate::setup::PluginSettings {
                standard: crate::setup::dialog::Standard::Nfpa,
                ..Default::default()
            })
            .expect("settings"),
        );
        let default = spri_geom::applied_summary(&project.network);
        let gathered = crate::calc::Gathered {
            project,
            entity_map: EntityMap::default(),
            issues: Vec::new(),
            inactive_emitters: std::collections::BTreeSet::new(),
        };
        let digest = build(&gathered);
        assert_eq!(default.elbows_45, 0, "no 45° bend is priced");
        assert_eq!(
            digest.fittings.elbows_45, 1,
            "SPRI_CHECK uses the NFPA convention"
        );
    }

    #[test]
    fn a_pump_curve_with_a_pre_peak_rise_is_a_check_warning_not_an_error() {
        use spri_model::network::{CurvePoint, Pump};
        use spri_model::units::{Flow, Length};
        use spri_model::PumpId;

        let mut project = Project::new();
        let mut pump = Pump::new(PumpId::new(), "NKF 150-400");
        // Published Grundfos Fire NKF 150-400 ø410 mm shape (record 108).
        pump.curve = [(0.0, 60.8), (3333.0, 61.8), (9167.0, 51.7)]
            .iter()
            .map(|(flow, head)| CurvePoint {
                flow: Flow::from_l_min(*flow),
                head_m: Length::from_m(*head),
            })
            .collect();
        project.network.insert_pump(pump);
        let gathered = crate::calc::Gathered {
            project,
            entity_map: EntityMap::default(),
            issues: Vec::new(),
            inactive_emitters: std::collections::BTreeSet::new(),
        };
        let digest = build(&gathered);
        assert!(
            digest
                .errors
                .iter()
                .all(|error| !error.contains("pre-peak")),
            "a faithful published hump must not be rejected: {:?}",
            digest.errors
        );
        assert!(
            digest
                .warnings
                .iter()
                .any(|warning| warning.contains("PumpCurveRise")
                    && warning.contains("stable operating range")),
            "missing pump check warning in {:?}",
            digest.warnings
        );
    }
}
