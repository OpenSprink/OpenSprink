//! `SPRI_GROUP_COPY`: copy plugin elements by base point and destination
//! (Gruppenkopie, `PIP-16`). See the module documentation of
//! [`super`] for the user-facing behaviour.
//!
//! A copy is a new element in every respect that matters to the model: the
//! stamp, the class key and the design record carry a fresh id, the stored
//! presentation number is dropped (the topology assigns the next free number
//! on the next calculation) and runs of pipes get a fresh run id. The model
//! data kept per element id in the project record (emitter kind/catalog
//! reference, supply, valve and pump data) is duplicated under the new id.

use std::collections::HashMap;

use ocs_plugin_api::host::{
    CommandStep, EntityType, Handle, HostApi, InteractiveCommand, PreviewWire,
};
use spri_model::{EmitterId, PipeId, Project, PumpId, SupplyId, ValveId};

use super::{GroupFilter, STAMP_NUMBER_KEY};
use crate::draw::pipes::{encode_handles, parse_handles};
use crate::i18n::{t, tf};
use crate::persist::record::{self, ElementRecord};
use crate::persist::{self, EntityStamp};

/// Errors of a group copy.
#[derive(Debug, thiserror::Error)]
pub enum GroupCopyError {
    /// The host refused to add an entity.
    #[error("{}", crate::i18n::tf("grp.copy_host_refused", &[("operation", &.operation)]))]
    HostRefused {
        /// The refused host operation.
        operation: &'static str,
    },
    /// Reading or writing a stamp, a design record or the project failed.
    #[error("{0}")]
    Persist(#[from] persist::PersistError),
}

/// Design-record rows that belong to the original only (presentation numbers,
/// node numbers, derived fittings and the last results); the copy gets them
/// from its own calculation.
const ORIGINAL_ONLY_ROWS: [&str; 13] = [
    record::PIPE_NUMBER,
    record::PIPE_SUB_NUMBER,
    record::PIPE_REMARK,
    record::PIPE_NODE_START,
    record::PIPE_NODE_END,
    record::PIPE_FITTINGS_AUTO,
    record::PIPE_FLOW,
    record::PIPE_VELOCITY,
    record::PIPE_PRESSURE_LOSS,
    record::SPRINKLER_NUMBER,
    record::SPRINKLER_PRESSURE,
    record::VALVE_NUMBER,
    record::SUPPLY_NUMBER,
];

/// Interactive command: select, then base point, then destination point.
pub(super) struct CopyCommand {
    filter: GroupFilter,
    selected: Vec<Handle>,
    phase: Phase,
    base: [f64; 3],
}

/// Step of [`CopyCommand`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// Gathering the selection.
    Select,
    /// Waiting for the base point.
    Base,
    /// Waiting for the destination point.
    Destination,
}

impl CopyCommand {
    /// New command with an optional pre-selection.
    pub(super) fn new(filter: GroupFilter, preselected: Vec<Handle>) -> Self {
        Self {
            filter,
            selected: preselected,
            phase: Phase::Select,
            base: [0.0; 3],
        }
    }
}

impl InteractiveCommand for CopyCommand {
    fn prompt(&self) -> String {
        match self.phase {
            Phase::Select => t("grp.select_plugin_elements_to_copy"),
            Phase::Base => t("grp.copy_base_point"),
            Phase::Destination => t("grp.copy_destination_point"),
        }
        .to_string()
    }

    fn on_point(&mut self, pt: [f64; 3]) -> CommandStep {
        match self.phase {
            Phase::Select => CommandStep::NeedPoint,
            Phase::Base => {
                self.base = pt;
                self.phase = Phase::Destination;
                CommandStep::NeedPoint
            }
            Phase::Destination => {
                let delta = [
                    pt[0] - self.base[0],
                    pt[1] - self.base[1],
                    pt[2] - self.base[2],
                ];
                crate::command_line::dispatch(format!(
                    "SPRI_GROUP_COPY_APPLY {}|{}|{}",
                    encode_handles(&self.selected),
                    self.filter.encode(),
                    encode_delta(delta)
                ))
            }
        }
    }

    fn on_enter(&mut self) -> CommandStep {
        match self.phase {
            Phase::Select if self.selected.is_empty() => CommandStep::Cancel,
            Phase::Select => {
                self.phase = Phase::Base;
                CommandStep::NeedPoint
            }
            _ => CommandStep::Cancel,
        }
    }

    fn on_cursor_move(&mut self, pt: [f64; 3]) -> Vec<PreviewWire> {
        if self.phase != Phase::Destination {
            return Vec::new();
        }
        vec![PreviewWire::new(vec![self.base, pt])]
    }

    fn is_selection_gathering(&self) -> bool {
        self.phase == Phase::Select
    }

    fn accepts_drag_selection(&self) -> bool {
        self.phase == Phase::Select
    }

    fn on_selection_complete(&mut self, handles: Vec<Handle>) -> CommandStep {
        self.selected = handles;
        CommandStep::NeedPoint
    }
}

/// `dx,dy,dz` with full precision.
fn encode_delta(delta: [f64; 3]) -> String {
    format!("{},{},{}", delta[0], delta[1], delta[2])
}

/// Parse the `dx,dy,dz` part of a copy payload.
fn parse_delta(text: &str) -> Option<[f64; 3]> {
    let mut parts = text.split(',').map(|part| part.trim().parse::<f64>().ok());
    let delta = [parts.next()??, parts.next()??, parts.next()??];
    (parts.next().is_none() && delta.iter().all(|value| value.is_finite())).then_some(delta)
}

/// `SPRI_GROUP_COPY_APPLY handles|filter|dx,dy,dz`.
pub(super) fn apply_copy(host: &mut dyn HostApi, command: &str, payload: &str) {
    let mut parts = payload.splitn(3, '|');
    let (Some(handle_text), Some(filter_text), Some(delta_text)) =
        (parts.next(), parts.next(), parts.next())
    else {
        host.push_error(&tf("grp.malformed_payload", &[("command", &command)]));
        return;
    };
    let handles = match parse_handles(handle_text) {
        Ok(handles) if !handles.is_empty() => handles,
        Ok(_) => {
            host.push_info(&tf("grp.nothing_selected", &[("command", &command)]));
            return;
        }
        Err(error) => {
            host.push_error(&format!("{command}: {error}"));
            return;
        }
    };
    let filter = match GroupFilter::parse(filter_text.split_whitespace().map(str::to_string)) {
        Ok(filter) => filter,
        Err(error) => {
            host.push_error(&format!("{command}: {error}"));
            return;
        }
    };
    let Some(delta) = parse_delta(delta_text) else {
        host.push_error(&tf("grp.malformed_payload", &[("command", &command)]));
        return;
    };

    crate::undo::begin(host, t("grp.copy_plugin_elements"));
    let result = copy_elements(host, &handles, &filter, delta);
    crate::undo::end(host);
    match result {
        Ok(copied) if copied.is_empty() => {
            host.push_info(&tf("grp.nothing_selected", &[("command", &command)]));
        }
        Ok(copied) => {
            host.push_info(&tf(
                "grp.plugin_element_s_copied",
                &[("count", &copied.len())],
            ));
            if let Err(error) = host.set_selection(&copied) {
                host.push_error(&format!("{command}: {error}"));
            }
        }
        Err(error) => host.push_error(&format!("{command}: {error}")),
    }
}

/// Copy the plugin elements among `handles` that `filter` selects, moved by
/// `delta` (m, drawing units). Returns the handles of the new entities.
///
/// Design areas and result labels are skipped; plain CAD entities are never
/// touched.
///
/// # Errors
/// [`GroupCopyError`] when the host refuses an entity or a stamp, record or
/// project write fails. Elements copied before the error stay (the caller
/// closes the undo group, so one undo removes them).
pub fn copy_elements(
    host: &mut dyn HostApi,
    handles: &[Handle],
    filter: &GroupFilter,
    delta: [f64; 3],
) -> Result<Vec<Handle>, GroupCopyError> {
    let mut project = persist::load_project(host)?;
    let mut project_changed = false;
    let mut run_map: HashMap<PipeId, PipeId> = HashMap::new();
    let mut copied = Vec::new();

    for &handle in handles {
        let Ok(Some(stamp)) = persist::read_stamp(host, handle) else {
            continue;
        };
        if !filter.matches(&stamp) {
            continue;
        }
        let Some(new_stamp) = fresh_stamp(&stamp, &mut run_map) else {
            continue;
        };
        let Some(entity) = host
            .document()
            .get_entity(handle)
            .and_then(|entity| translated(entity, delta))
        else {
            continue;
        };
        let new_handle = host.add_entity(entity);
        if new_handle.is_null() {
            return Err(GroupCopyError::HostRefused {
                operation: "add_entity",
            });
        }
        persist::write_stamp(host, new_handle, &new_stamp)?;
        copy_design_record(host, &stamp, &new_stamp)?;
        if let Some(project) = project.as_mut() {
            project_changed |= duplicate_model_entry(project, &stamp, &new_stamp);
        }
        copied.push(new_handle);
    }
    if let (Some(project), true) = (project.as_ref(), project_changed) {
        persist::save_project(host, project)?;
    }
    Ok(copied)
}

/// `entity` moved by `delta`; `None` for entity types the plugin does not
/// stamp. The copy has no handle (the host assigns one).
fn translated(entity: &EntityType, delta: [f64; 3]) -> Option<EntityType> {
    let mut entity = entity.clone();
    match &mut entity {
        EntityType::Line(line) => {
            for point in [&mut line.start, &mut line.end] {
                point.x += delta[0];
                point.y += delta[1];
                point.z += delta[2];
            }
        }
        EntityType::Insert(insert) => {
            insert.insert_point.x += delta[0];
            insert.insert_point.y += delta[1];
            insert.insert_point.z += delta[2];
        }
        _ => return None,
    }
    entity.common_mut().handle = Handle::NULL;
    Some(entity)
}

/// The stamp of a copy of the element stamped `stamp`: new id, no stored
/// number, run ids remapped through `run_map` (one new run id per old run).
/// `None` for design areas and result labels.
fn fresh_stamp(stamp: &EntityStamp, run_map: &mut HashMap<PipeId, PipeId>) -> Option<EntityStamp> {
    let mut fresh = match stamp {
        EntityStamp::Pipe(pipe) => {
            let mut pipe = pipe.clone();
            pipe.id = PipeId::new();
            pipe.run = pipe
                .run
                .map(|run| *run_map.entry(run).or_insert_with(PipeId::new));
            EntityStamp::Pipe(pipe)
        }
        EntityStamp::Emitter(emitter) => {
            let mut emitter = emitter.clone();
            emitter.id = EmitterId::new();
            // A copy outside the original area must not silently join it
            // through the `area` stamp.
            emitter.design_area_number = None;
            EntityStamp::Emitter(emitter)
        }
        EntityStamp::Valve(valve) => {
            let mut valve = valve.clone();
            valve.id = ValveId::new();
            EntityStamp::Valve(valve)
        }
        EntityStamp::Supply(supply) => {
            let mut supply = supply.clone();
            supply.id = SupplyId::new();
            EntityStamp::Supply(supply)
        }
        EntityStamp::Pump(pump) => {
            let mut pump = pump.clone();
            pump.id = PumpId::new();
            EntityStamp::Pump(pump)
        }
        EntityStamp::Area(_) | EntityStamp::Result(_) => return None,
    };
    if let EntityStamp::Pipe(stamp) = &mut fresh {
        // The copy gets its own numbering and must not inherit the original's
        // manual identity.
        for key in [
            crate::draw::pipes::EXTRA_NUMBER,
            crate::draw::pipes::EXTRA_SUB_NUMBER,
            crate::draw::pipes::EXTRA_REMARK,
            crate::draw::pipes::EXTRA_IDENTITY_SET,
        ] {
            stamp.extra.remove(key);
        }
    }
    let extra = match &mut fresh {
        EntityStamp::Pipe(stamp) => &mut stamp.extra,
        EntityStamp::Emitter(stamp) => &mut stamp.extra,
        EntityStamp::Valve(stamp) => &mut stamp.extra,
        EntityStamp::Supply(stamp) => &mut stamp.extra,
        EntityStamp::Pump(stamp) => &mut stamp.extra,
        EntityStamp::Area(stamp) => &mut stamp.extra,
        EntityStamp::Result(stamp) => &mut stamp.extra,
    };
    extra.remove(STAMP_NUMBER_KEY);
    Some(fresh)
}

/// Give the copy the editable design-record rows of the original under the
/// new id (the stamp write created the base record; this overlays the
/// original's values such as fittings or special equivalent length).
fn copy_design_record(
    host: &mut dyn HostApi,
    original: &EntityStamp,
    copy: &EntityStamp,
) -> Result<(), persist::PersistError> {
    let (Some(old_id), Some(new_id)) = (original.id(), copy.id()) else {
        return Ok(());
    };
    let Some(source) = record::read_element_record(host, old_id)? else {
        return Ok(());
    };
    let mut duplicate = ElementRecord::new(new_id.to_string());
    duplicate.pairs = source
        .pairs
        .into_iter()
        .filter(|(name, _)| !ORIGINAL_ONLY_ROWS.contains(&name.as_str()))
        .collect();
    // Keep the base rows the stamp write created for names the original lacks.
    if let Some(mut base) = record::read_element_record(host, new_id)? {
        base.merge_from(&duplicate);
        duplicate = base;
    }
    record::write_element_record(host, &duplicate)
}

/// Duplicate the project-record model entry of the original under the copy's
/// id (kind, catalog reference, supply/pump/valve data) without its number.
/// Returns whether the project changed. Pipes are rebuilt from the stamp.
fn duplicate_model_entry(
    project: &mut Project,
    original: &EntityStamp,
    copy: &EntityStamp,
) -> bool {
    let network = &mut project.network;
    match (original, copy) {
        (EntityStamp::Emitter(old), EntityStamp::Emitter(new)) => {
            let Some(mut emitter) = network.emitters.get(&old.id).cloned() else {
                return false;
            };
            emitter.id = new.id;
            emitter.number.clear();
            emitter.design_area = None;
            network.insert_emitter(emitter);
        }
        (EntityStamp::Valve(old), EntityStamp::Valve(new)) => {
            let Some(mut valve) = network.valves.get(&old.id).cloned() else {
                return false;
            };
            valve.id = new.id;
            valve.number.clear();
            network.insert_valve(valve);
        }
        (EntityStamp::Supply(old), EntityStamp::Supply(new)) => {
            let Some(mut supply) = network.supplies.get(&old.id).cloned() else {
                return false;
            };
            supply.id = new.id;
            supply.number.clear();
            network.insert_supply(supply);
        }
        (EntityStamp::Pump(old), EntityStamp::Pump(new)) => {
            let Some(mut pump) = network.pumps.get(&old.id).cloned() else {
                return false;
            };
            pump.id = new.id;
            pump.number.clear();
            network.insert_pump(pump);
        }
        _ => return false,
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::persist::PipeStamp;

    fn pipe(run: Option<PipeId>) -> EntityStamp {
        let mut extra = std::collections::BTreeMap::new();
        extra.insert(STAMP_NUMBER_KEY.to_string(), "R1".to_string());
        extra.insert("eps".to_string(), "0.05".to_string());
        EntityStamp::Pipe(PipeStamp {
            id: PipeId::new(),
            role: Some(spri_model::PipeRole::Strangrohr),
            nominal_dn_mm: Some(50),
            series: Some("DIN".to_string()),
            geometry: None,
            run,
            extra,
        })
    }

    #[test]
    fn copied_records_drop_pipe_sub_number_and_remark() {
        for row in [record::PIPE_SUB_NUMBER, record::PIPE_REMARK] {
            assert!(
                ORIGINAL_ONLY_ROWS.contains(&row),
                "{row} must not be copied from the original"
            );
        }
    }

    #[test]
    fn copy_stamp_keeps_data_but_gets_new_id_and_no_number() {
        let run = PipeId::new();
        let mut original = pipe(Some(run));
        let EntityStamp::Pipe(original_pipe) = &mut original else {
            panic!("pipe stamp");
        };
        original_pipe.extra.insert(
            crate::draw::pipes::EXTRA_NUMBER.to_string(),
            "R7".to_string(),
        );
        original_pipe.extra.insert(
            crate::draw::pipes::EXTRA_SUB_NUMBER.to_string(),
            "S2".to_string(),
        );
        original_pipe.extra.insert(
            crate::draw::pipes::EXTRA_REMARK.to_string(),
            "Druckleitung".to_string(),
        );
        original_pipe.extra.insert(
            crate::draw::pipes::EXTRA_IDENTITY_SET.to_string(),
            "1".to_string(),
        );
        let mut runs = HashMap::new();
        let first = fresh_stamp(&original, &mut runs).expect("pipe copies");
        let (EntityStamp::Pipe(old), EntityStamp::Pipe(new)) = (&original, &first) else {
            panic!("pipe stamps");
        };
        assert_ne!(old.id, new.id, "new element id");
        assert_eq!((new.role, new.nominal_dn_mm), (old.role, old.nominal_dn_mm));
        assert_eq!(new.series, old.series);
        assert_eq!(new.extra.get("eps").map(String::as_str), Some("0.05"));
        assert!(!new.extra.contains_key(STAMP_NUMBER_KEY), "number dropped");
        for key in [
            crate::draw::pipes::EXTRA_NUMBER,
            crate::draw::pipes::EXTRA_SUB_NUMBER,
            crate::draw::pipes::EXTRA_REMARK,
            crate::draw::pipes::EXTRA_IDENTITY_SET,
        ] {
            assert!(
                !new.extra.contains_key(key),
                "the copy must not inherit {key}"
            );
        }
        assert_ne!(new.run, Some(run), "the copy forms its own run");
        // The next pipe of the same old run joins the same new run.
        let second = fresh_stamp(&pipe(Some(run)), &mut runs).expect("pipe copies");
        let EntityStamp::Pipe(second) = second else {
            panic!("pipe stamp");
        };
        assert_eq!(second.run, new.run);
    }

    #[test]
    fn areas_and_labels_are_not_copied() {
        let mut runs = HashMap::new();
        let area = EntityStamp::Area(crate::persist::AreaStamp {
            id: spri_model::DesignAreaId::new(),
            number: None,
            extra: Default::default(),
        });
        assert!(fresh_stamp(&area, &mut runs).is_none());
        let label = EntityStamp::Result(crate::persist::ResultStamp {
            id: None,
            extra: Default::default(),
        });
        assert!(fresh_stamp(&label, &mut runs).is_none());
    }

    #[test]
    fn command_walks_select_base_destination_and_dispatches_the_copy() {
        let filter = GroupFilter {
            kind: Some(super::super::GroupKind::Pipe),
            dn_mm: Some(50),
            ..GroupFilter::default()
        };
        let mut command = CopyCommand::new(filter, Vec::new());
        assert!(command.is_selection_gathering());
        assert!(matches!(command.on_enter(), CommandStep::Cancel), "empty");

        let step = command.on_selection_complete(vec![Handle::new(7), Handle::new(9)]);
        assert!(matches!(step, CommandStep::NeedPoint));
        assert!(matches!(command.on_enter(), CommandStep::NeedPoint));
        assert!(!command.is_selection_gathering(), "now asking for points");
        assert_eq!(command.prompt(), "Base point:");
        assert!(command.on_cursor_move([0.0; 3]).is_empty());
        assert!(matches!(
            command.on_point([1.0, 2.0, 0.0]),
            CommandStep::NeedPoint
        ));
        assert_eq!(command.prompt(), "Destination point:");
        assert_eq!(
            command.on_cursor_move([5.0, 5.0, 0.0]).len(),
            1,
            "rubber band"
        );
        match command.on_point([4.0, 7.5, 0.0]) {
            CommandStep::Dispatch(text) => {
                assert_eq!(
                    crate::command_line::decode(&text),
                    "SPRI_GROUP_COPY_APPLY 7,9|kind=pipe dn=50|3,5.5,0"
                );
            }
            _ => panic!("the destination point dispatches the copy"),
        }
    }

    #[test]
    fn delta_round_trips_and_rejects_garbage() {
        let delta = [1.5, -2.25, 0.0];
        assert_eq!(parse_delta(&encode_delta(delta)), Some(delta));
        assert_eq!(parse_delta("1,2"), None);
        assert_eq!(parse_delta("1,2,3,4"), None);
        assert_eq!(parse_delta("1,x,3"), None);
        assert_eq!(parse_delta("1,inf,3"), None);
    }

    #[test]
    fn payload_keeps_the_filter_with_its_spaces() {
        assert_eq!(
            super::super::payload_of(
                "SPRI_GROUP_COPY_APPLY 1,2|kind=pipe dn=50|1,2,3",
                "SPRI_GROUP_COPY_APPLY"
            ),
            "1,2|kind=pipe dn=50|1,2,3"
        );
    }
}
