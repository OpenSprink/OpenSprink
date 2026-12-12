//! Design areas (Wirkflächen) on the model: one **current** design area, sprinklers toggled
//! in and out of it by clicking, the current area's sprinklers drawn in their own colour, and the
//! calculation always running the current area.
//!
//! The `ewirkfl` command keeps the current area number in the
//! project data; the command is a pick loop where clicking a sprinkler of the current area toggles
//! it, and clicking one of another area moves it into the current area. We do the same:
//!
//! | Command | What it does |
//! |---|---|
//! | `SPRI_DESIGNAREA [n]` | Make area `n` current (create it if needed; area 1 when the drawing has none) and start picking. |
//! | `SPRI_DESIGNAREA_PICK n\|h,h…` | Toggle the picked sprinklers in area `n`, recolour, pick again. |
//! | `SPRI_DESIGNAREA_NEW` | Create the next area, make it current and start picking. |
//! | `SPRI_DESIGNAREA_SET n` | Make area `n` current (panel button). |
//! | `SPRI_DESIGNAREA_EDIT [n]` | Number, name, density and area size of an area. |
//! | `SPRI_DESIGNAREA_DELETE [n]` | Delete an area after a confirmation. |
//! | `SPRI_DESIGNAREA_SHOW` | Recolour the drawing (after opening a drawing). |
//!
//! The current area is `ProjectHeader::active_area_number`, the one field the calculation reads
//! (`features::dry::area_for_calculation`).

use std::collections::BTreeSet;

use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};
use ocs_plugin_api::host::acadrust::types::Color;
use ocs_plugin_api::host::{CommandStep, EntityType, Handle, HostApi, InteractiveCommand};
use spri_model::{DesignArea, DesignAreaId, EmitterId, EmitterKind, Project, ProtectionColumn};

use super::Feature;
use crate::i18n::{t, tf};
use crate::persist::{
    find_stamped_entities, load_project, read_stamp, save_project, write_stamp, EntityStamp,
};

/// Colour of the current design area's sprinklers (ACI 30, orange): distinct from the layer
/// colours the plugin uses and from the result overlay's classes.
pub const CURRENT_AREA_COLOR: Color = Color::Index(30);

/// Feature registration.
pub static FEATURE: Feature = Feature {
    name: "design_area",
    commands: &[
        "SPRI_DESIGNAREA",
        "SPRI_EWIRKFL",
        "SPRI_DESIGNAREA_PICK",
        "SPRI_DESIGNAREA_NEW",
        "SPRI_DESIGNAREA_SET",
        "SPRI_DESIGNAREA_EDIT",
        "SPRI_DESIGNAREA_EDIT_APPLY",
        "SPRI_DESIGNAREA_DELETE",
        "SPRI_DESIGNAREA_DELETE_APPLY",
        "SPRI_DESIGNAREA_GROUP_HIDE",
        "SPRI_DESIGNAREA_GROUP_SHOW",
        "SPRI_DESIGNAREA_GROUP_DELETE",
        "SPRI_DESIGNAREA_GROUP_DELETE_APPLY",
        "SPRI_DESIGNAREA_SHOW",
    ],
    dispatch,
    tools: &[],
};

fn dispatch(host: &mut dyn HostApi, cmd: &str) -> bool {
    let (name, rest) = match cmd.split_once(char::is_whitespace) {
        Some((name, rest)) => (name, rest.trim()),
        None => (cmd.trim(), ""),
    };
    let result = match name {
        "SPRI_DESIGNAREA" | "SPRI_EWIRKFL" => start(host, non_empty(rest)),
        "SPRI_DESIGNAREA_PICK" => apply_pick(host, rest),
        "SPRI_DESIGNAREA_NEW" => start_new(host),
        "SPRI_DESIGNAREA_SET" => set_current_command(host, rest),
        "SPRI_DESIGNAREA_EDIT" => start_edit(host, non_empty(rest)),
        "SPRI_DESIGNAREA_EDIT_APPLY" => apply_edit(host, rest),
        "SPRI_DESIGNAREA_DELETE" => start_delete(host, non_empty(rest)),
        "SPRI_DESIGNAREA_DELETE_APPLY" => apply_delete(host, rest),
        "SPRI_DESIGNAREA_GROUP_HIDE" => set_group_visible(host, rest, false),
        "SPRI_DESIGNAREA_GROUP_SHOW" => set_group_visible(host, rest, true),
        "SPRI_DESIGNAREA_GROUP_DELETE" => start_group_delete(host, rest),
        "SPRI_DESIGNAREA_GROUP_DELETE_APPLY" => apply_group_delete(host, rest),
        "SPRI_DESIGNAREA_SHOW" => load(host).and_then(|project| {
            show(host, &project)?;
            Ok(())
        }),
        _ => return false,
    };
    if let Err(message) = result {
        host.push_error(&format!("{name}: {message}"));
    }
    crate::calc::refresh_panel_from_record(host);
    true
}

fn non_empty(text: &str) -> Option<&str> {
    let text = text.trim();
    (!text.is_empty()).then_some(text)
}

type Outcome = Result<(), String>;

/// Layers and symbol blocks exist before anything is drawn or recoloured (idempotent).
fn ensure_setup(host: &mut dyn HostApi) -> bool {
    match crate::setup::bootstrap::bootstrap(host) {
        Ok(_) => true,
        Err(error) => {
            host.push_error(&format!("SPRI_SETUP: {error}"));
            false
        }
    }
}

fn load(host: &mut dyn HostApi) -> Result<Project, String> {
    match load_project(host) {
        Ok(Some(project)) => Ok(project),
        Ok(None) => {
            let (header, _) = crate::setup::current_state();
            let mut project = Project::new();
            project.header = header;
            Ok(project)
        }
        Err(error) => Err(error.to_string()),
    }
}

fn save(host: &mut dyn HostApi, project: &Project) -> Outcome {
    save_project(host, project).map_err(|error| error.to_string())
}

// -------------------------------------------------------------------------------------------------
// Model helpers (pure, unit-tested)
// -------------------------------------------------------------------------------------------------

/// Index of the current design area: the project's chosen number, else the first area.
pub fn current_index(project: &Project) -> Option<usize> {
    crate::features::dry::area_for_calculation(project)
}

/// The current design area.
pub fn current(project: &Project) -> Option<&DesignArea> {
    current_index(project).map(|index| &project.design_areas[index])
}

/// Index of the area numbered `number` (case-insensitive, trimmed).
pub fn find(project: &Project, number: &str) -> Option<usize> {
    let number = number.trim();
    project
        .design_areas
        .iter()
        .position(|area| area.number.trim().eq_ignore_ascii_case(number))
}

/// The next free numeric area number ("1" for a drawing without areas).
pub fn next_number(project: &Project) -> String {
    let last = project
        .design_areas
        .iter()
        .filter_map(|area| area.number.trim().parse::<usize>().ok())
        .max()
        .unwrap_or(0);
    (last + 1).to_string()
}

/// Create an empty area `number` with the project's design density and area, the first free
/// ceiling/rack column, and make it current. Returns its index.
pub fn create(project: &mut Project, number: &str) -> usize {
    let column = ProtectionColumn::ALL
        .iter()
        .copied()
        .find(|column| {
            !project
                .design_areas
                .iter()
                .any(|area| area.column == *column)
        })
        .unwrap_or(ProtectionColumn::Ceiling);
    let mut area = DesignArea::new(
        DesignAreaId::new(),
        number.trim(),
        project.header.design_density_mm_min,
        project.header.design_area_m2,
    );
    area.column = column;
    // A new area joins the current area's group.
    area.group = current(project)
        .map(|current| current.group.clone())
        .unwrap_or_default();
    project.design_areas.push(area);
    project.header.active_area_number = number.trim().to_string();
    project.design_areas.len() - 1
}

/// Make area `index` current.
pub fn make_current(project: &mut Project, index: usize) {
    project.header.active_area_number = project.design_areas[index].number.trim().to_string();
}

/// What a pick did to one sprinkler.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Toggle {
    /// Added to the area.
    Added,
    /// Removed from the area.
    Removed,
}

/// Toggle `emitter` in area `index`: a member of the area leaves it; any other sprinkler
/// joins it and stays in its other areas (one head is often part of several calculations).
/// Keeps `sprinkler_count` and the emitter's `design_area` in step with `members`.
pub fn toggle(project: &mut Project, index: usize, emitter: EmitterId) -> Toggle {
    let target = project.design_areas[index].id;
    let outcome = if let Some(position) = project.design_areas[index]
        .members
        .iter()
        .position(|id| *id == emitter)
    {
        project.design_areas[index].members.remove(position);
        Toggle::Removed
    } else {
        project.design_areas[index].members.push(emitter);
        Toggle::Added
    };
    for area in &mut project.design_areas {
        area.sprinkler_count = area.members.len() as i32;
    }
    let area = match outcome {
        Toggle::Added => Some(target),
        Toggle::Removed => first_area_of(project, emitter).map(|i| project.design_areas[i].id),
    };
    if let Some(model) = project.network.emitters.get_mut(&emitter) {
        model.design_area = area;
    }
    outcome
}

/// Index of the first design area that has `emitter` as a member.
pub fn first_area_of(project: &Project, emitter: EmitterId) -> Option<usize> {
    project
        .design_areas
        .iter()
        .position(|area| area.members.contains(&emitter))
}

/// Delete area `index`; its sprinklers belong to no area afterwards. The current area becomes the
/// first remaining one (or none).
pub fn delete(project: &mut Project, index: usize) -> DesignArea {
    let area = project.design_areas.remove(index);
    for id in &area.members {
        // A head shared with another area stays in that one.
        let other = first_area_of(project, *id).map(|i| project.design_areas[i].id);
        if let Some(model) = project.network.emitters.get_mut(id) {
            model.design_area = other;
        }
    }
    let was_current = project
        .header
        .active_area_number
        .trim()
        .eq_ignore_ascii_case(area.number.trim());
    if was_current {
        project.header.active_area_number = project
            .design_areas
            .first()
            .map(|first| first.number.trim().to_string())
            .unwrap_or_default();
    }
    area
}

/// Sum of the members' coverage areas in m² (the "actual" area of the picked sprinklers).
pub fn covered_m2(project: &Project, area: &DesignArea) -> f64 {
    area.members
        .iter()
        .filter_map(|id| project.network.emitters.get(id))
        .filter_map(|emitter| emitter.coverage_area_m2)
        .filter(|value| value.is_finite() && *value > 0.0)
        // `fold` from +0.0: `sum` of no values is -0.0, which prints as "-0".
        .fold(0.0, |total, value| total + value)
}

// -------------------------------------------------------------------------------------------------
// Picking loop
// -------------------------------------------------------------------------------------------------

/// The pick loop of one area. Every pick (click or window) toggles the picked sprinklers through
/// `SPRI_DESIGNAREA_PICK`, which recolours and starts the loop again; Enter ends it.
///
/// A click on a sprinkler selects the branch pipe running through the symbol's centre, not the
/// sprinkler, and a plain point is
/// object-snapped to the pipe. So a selection without a sprinkler is resolved to the sprinkler
/// nearest the cursor, whose position the host reports unsnapped.
pub struct PickCommand {
    number: String,
    members: usize,
    /// Every sprinkler insert and its plan position.
    sprinklers: Vec<(Handle, [f64; 2])>,
    /// Last cursor position.
    cursor: Option<[f64; 3]>,
    /// [`PICK_RADIUS_M`] in drawing units.
    pick_radius: f64,
}

/// How close (plan, metres) the cursor must be to a sprinkler to pick it.
const PICK_RADIUS_M: f64 = 0.6;

impl PickCommand {
    fn nearest(&self, pt: [f64; 3]) -> Option<(Handle, [f64; 2])> {
        self.sprinklers
            .iter()
            .map(|(handle, at)| (*handle, *at, (at[0] - pt[0]).hypot(at[1] - pt[1])))
            .filter(|(_, _, distance)| *distance <= self.pick_radius)
            .min_by(|a, b| a.2.total_cmp(&b.2))
            .map(|(handle, at, _)| (handle, at))
    }

    fn dispatch_pick(&self, handles: &[Handle]) -> CommandStep {
        let list = handles
            .iter()
            .map(|handle| handle.value().to_string())
            .collect::<Vec<_>>()
            .join(",");
        crate::command_line::dispatch(format!("SPRI_DESIGNAREA_PICK {}|{}", self.number, list))
    }
}

impl InteractiveCommand for PickCommand {
    fn prompt(&self) -> String {
        tf(
            "area.pick_prompt",
            &[("number", &self.number), ("count", &self.members)],
        )
    }

    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }

    fn is_selection_gathering(&self) -> bool {
        true
    }

    fn accepts_drag_selection(&self) -> bool {
        true
    }

    fn on_cursor_move(&mut self, pt: [f64; 3]) -> Vec<ocs_plugin_api::host::PreviewWire> {
        self.cursor = Some(pt);
        // Ring the sprinkler a click would pick.
        self.nearest(pt)
            .map(|(_, at)| {
                vec![ocs_plugin_api::host::PreviewWire::Circle {
                    center: [at[0], at[1], pt[2]],
                    radius: 0.35,
                    color: None,
                }]
            })
            .unwrap_or_default()
    }

    fn on_selection_complete(&mut self, handles: Vec<Handle>) -> CommandStep {
        let sprinklers: Vec<Handle> = handles
            .iter()
            .copied()
            .filter(|handle| {
                self.sprinklers
                    .iter()
                    .any(|(sprinkler, _)| sprinkler == handle)
            })
            .collect();
        if !sprinklers.is_empty() {
            return self.dispatch_pick(&sprinklers);
        }
        // Only the pipe through a symbol was hit: the sprinkler under the cursor.
        match self.cursor.and_then(|cursor| self.nearest(cursor)) {
            Some((handle, _)) => self.dispatch_pick(&[handle]),
            None => CommandStep::NeedPoint,
        }
    }

    fn on_enter(&mut self) -> CommandStep {
        CommandStep::Done
    }
}

fn start_picking(host: &mut dyn HostApi, project: &Project, index: usize) {
    let area = &project.design_areas[index];
    let sprinklers: Vec<(Handle, [f64; 2])> = find_stamped_entities(host)
        .map(|found| {
            found
                .into_iter()
                .filter(|item| matches!(item.stamp, EntityStamp::Emitter(_)))
                .filter_map(|item| match host.document().get_entity(item.handle) {
                    Some(EntityType::Insert(insert)) => {
                        Some((item.handle, [insert.insert_point.x, insert.insert_point.y]))
                    }
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default();
    let pick_radius = PICK_RADIUS_M * crate::drawing_units::units_per_metre(host);
    crate::interactive::start(
        host,
        Box::new(PickCommand {
            number: area.number.clone(),
            members: area.members.len(),
            sprinklers,
            cursor: None,
            pick_radius,
        }),
    );
}

/// `SPRI_DESIGNAREA [n]`.
fn start(host: &mut dyn HostApi, number: Option<&str>) -> Outcome {
    if !ensure_setup(host) {
        return Ok(());
    }
    let mut project = load(host)?;
    let index = match number {
        Some(number) => match find(&project, number) {
            Some(index) => {
                make_current(&mut project, index);
                index
            }
            None => create(&mut project, number),
        },
        None => match current_index(&project) {
            Some(index) => {
                make_current(&mut project, index);
                index
            }
            None => create(&mut project, "1"),
        },
    };
    save(host, &project)?;
    show(host, &project)?;
    start_picking(host, &project, index);
    Ok(())
}

/// `SPRI_DESIGNAREA_NEW`.
fn start_new(host: &mut dyn HostApi) -> Outcome {
    if !ensure_setup(host) {
        return Ok(());
    }
    let mut project = load(host)?;
    let number = next_number(&project);
    let index = create(&mut project, &number);
    save(host, &project)?;
    show(host, &project)?;
    host.push_info(&tf("area.created", &[("number", &number)]));
    start_picking(host, &project, index);
    Ok(())
}

/// `SPRI_DESIGNAREA_PICK n|h,h…`.
fn apply_pick(host: &mut dyn HostApi, payload: &str) -> Outcome {
    let (number, list) = payload
        .split_once('|')
        .ok_or_else(|| format!("malformed pick '{payload}'"))?;
    let mut project = load(host)?;
    let index = find(&project, number).ok_or_else(|| tf("area.unknown", &[("number", &number)]))?;
    let mut added = 0usize;
    let mut removed = 0usize;
    let mut ignored = 0usize;
    for token in list.split(',').filter(|token| !token.trim().is_empty()) {
        let handle = token
            .trim()
            .parse::<u64>()
            .map(Handle::new)
            .map_err(|_| format!("bad handle '{token}'"))?;
        match read_stamp(host, handle) {
            Ok(Some(EntityStamp::Emitter(mut stamp))) if is_sprinkler(&project, stamp.id) => {
                match toggle(&mut project, index, stamp.id) {
                    Toggle::Removed => {
                        removed += 1;
                        // The stamp names an area it is still in (it adds the head to
                        // that area at the next calculation), or none.
                        stamp.design_area_number = first_area_of(&project, stamp.id)
                            .map(|i| project.design_areas[i].number.trim().to_string());
                    }
                    Toggle::Added => {
                        added += 1;
                        stamp.design_area_number = Some(number.trim().to_string());
                        // A head picked into a design area flows: picking it activates it.
                        stamp.active = Some(true);
                    }
                }
                write_stamp(host, handle, &EntityStamp::Emitter(stamp))
                    .map_err(|error| error.to_string())?;
            }
            _ => ignored += 1,
        }
    }
    make_current(&mut project, index);
    save(host, &project)?;
    show(host, &project)?;
    // The host keeps the picked sprinklers selected and reports the whole growing selection
    // to the next pick; without clearing it, the next pick toggled the earlier ones out again
    // (a window of three plus one more left one sprinkler in the area).
    let _ = host.set_selection(&[]);
    let area = &project.design_areas[index];
    host.push_info(&tf(
        "area.picked",
        &[
            ("number", &area.number),
            ("added", &added),
            ("removed", &removed),
            ("count", &area.members.len()),
        ],
    ));
    if ignored > 0 {
        host.push_info(&tf("area.ignored", &[("count", &ignored)]));
    }
    start_picking(host, &project, index);
    Ok(())
}

/// A sprinkler or nozzle (hydrants and external elements are not part of a design area). An
/// emitter the stored model does not know yet (drawn after the last save) counts as a sprinkler.
fn is_sprinkler(project: &Project, id: EmitterId) -> bool {
    project.network.emitters.get(&id).map_or(true, |emitter| {
        matches!(emitter.kind, EmitterKind::Sprinkler | EmitterKind::Nozzle)
    })
}

/// `SPRI_DESIGNAREA_SET n`.
fn set_current_command(host: &mut dyn HostApi, number: &str) -> Outcome {
    let mut project = load(host)?;
    let index = find(&project, number).ok_or_else(|| tf("area.unknown", &[("number", &number)]))?;
    make_current(&mut project, index);
    save(host, &project)?;
    show(host, &project)?;
    let area = &project.design_areas[index];
    host.push_info(&tf(
        "area.now_current",
        &[("number", &area.number), ("count", &area.members.len())],
    ));
    Ok(())
}

/// Recolour the drawing from its project record (after the project dialog changed the current
/// area). Silent when the drawing has no project yet.
pub fn refresh_display(host: &mut dyn HostApi) {
    if let Ok(Some(project)) = load_project(host) {
        if let Err(error) = show(host, &project) {
            host.push_info(&tf("area.symbol_refresh_failed", &[("error", &error)]));
        }
    }
}

// -------------------------------------------------------------------------------------------------
// Display: the current area's sprinklers in their own colour
// -------------------------------------------------------------------------------------------------

/// Colour every sprinkler of the current area with [`CURRENT_AREA_COLOR`] and every other
/// sprinkler ByLayer. Returns the number of recoloured sprinklers.
pub fn show(host: &mut dyn HostApi, project: &Project) -> Result<usize, String> {
    let members: BTreeSet<EmitterId> = current(project)
        .map(|area| area.members.iter().copied().collect())
        .unwrap_or_default();
    let stamped: Vec<_> = find_stamped_entities(host)
        .map_err(|error| error.to_string())?
        .into_iter()
        .filter(|item| matches!(item.stamp, EntityStamp::Emitter(_)))
        .collect();
    let handles: Vec<Handle> = stamped.iter().map(|item| item.handle).collect();
    ensure_byblock_symbols(host, &handles);
    let mut changed = 0usize;
    for item in stamped {
        let EntityStamp::Emitter(stamp) = &item.stamp else {
            continue;
        };
        let Some(EntityType::Insert(mut insert)) = host.document().get_entity(item.handle).cloned()
        else {
            continue;
        };
        let wanted = if members.contains(&stamp.id) {
            CURRENT_AREA_COLOR
        } else {
            Color::ByLayer
        };
        if insert.common.color != wanted {
            insert.common.color = wanted;
            if host.update_entity(EntityType::Insert(insert)) {
                changed += 1;
            }
        }
    }
    Ok(changed)
}

/// Make sure the sprinkler symbols take their insert's colour (outline members ByBlock), so the
/// current-area colour shows. Works from the blocks the sprinkler inserts actually use, so
/// drawings made with older symbol blocks (`SPRI_SPRINKLER`, imported symbols) are fixed too;
/// each block is rewritten at most once.
fn ensure_byblock_symbols(host: &mut dyn HostApi, sprinklers: &[Handle]) {
    let blocks: BTreeSet<String> = sprinklers
        .iter()
        .filter_map(|handle| match host.document().get_entity(*handle) {
            Some(EntityType::Insert(insert)) => Some(insert.block_name.clone()),
            _ => None,
        })
        .collect();
    for name in blocks {
        let Some(members) = host
            .document()
            .block_records
            .get(&name)
            .map(|record| record.entity_handles.clone())
        else {
            continue;
        };
        // Recolour the outline members in place; the host refreshes the block's cached
        // geometry on a member update.
        let mut failed = 0usize;
        for handle in members {
            let Some(mut entity) = host.document().get_entity(handle).cloned() else {
                continue;
            };
            if !is_outline(&entity) || entity.common().color == Color::ByBlock {
                continue;
            }
            entity.common_mut().color = Color::ByBlock;
            if !host.update_entity(entity) {
                failed += 1;
            }
        }
        if failed > 0 {
            host.push_info(&tf(
                "area.symbol_refresh_failed",
                &[("error", &format!("{name}: {failed}"))],
            ));
        }
    }
}

/// 2-D symbol outlines (lines, polylines, circles, arcs, hatches); 3-D bodies keep their layer
/// colour.
fn is_outline(entity: &EntityType) -> bool {
    !matches!(entity, EntityType::Face3D(_) | EntityType::Mesh(_))
}

// -------------------------------------------------------------------------------------------------
// Edit and delete dialogs
// -------------------------------------------------------------------------------------------------

/// Edit dialog of one area: number, name, design density, design area size.
pub struct EditCommand {
    original: String,
    number: String,
    label: String,
    group: String,
    density: f64,
    area_m2: f64,
    members: usize,
    pending: bool,
}

impl InteractiveCommand for EditCommand {
    fn prompt(&self) -> String {
        tf("area.edit_prompt", &[("number", &self.original)])
    }

    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }

    fn on_enter(&mut self) -> CommandStep {
        // The dialog closes the command; an Enter from the command line (OCS presses one after
        // a line with arguments) must not end it.
        CommandStep::NeedPoint
    }

    fn modal_dialog(&self) -> Option<DialogDef> {
        if !self.pending {
            return None;
        }
        let units = crate::units::current();
        use crate::units::Quantity;
        Some(
            DialogDef::new(tf("area.edit_title", &[("number", &self.original)]))
                .submit_label(t("common.ok"))
                .cancel_label(t("common.cancel"))
                .with_control(DialogControl::InfoText {
                    text: tf("area.edit_members", &[("count", &self.members)]),
                    align_h: None,
                })
                .with_control(DialogControl::Text {
                    id: "number".into(),
                    label: t("area.field.number").into(),
                    default: self.number.clone(),
                })
                .with_control(DialogControl::Text {
                    id: "label".into(),
                    label: t("area.field.label").into(),
                    default: self.label.clone(),
                })
                .with_control(DialogControl::Text {
                    id: "group".into(),
                    label: t("area.field.group").into(),
                    default: self.group.clone(),
                })
                .with_control(DialogControl::Number {
                    id: "density".into(),
                    label: tf(
                        "area.field.density",
                        &[("unit", &units.unit(Quantity::Density))],
                    ),
                    default: self.density,
                    min: Some(0.0),
                    max: None,
                    step: Some(0.5),
                })
                .with_control(DialogControl::Number {
                    id: "area".into(),
                    label: tf("area.field.area", &[("unit", &units.unit(Quantity::Area))]),
                    default: self.area_m2,
                    min: Some(0.0),
                    max: None,
                    step: Some(1.0),
                }),
        )
    }

    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        self.pending = false;
        let DialogResponse::Submitted(values) = response else {
            return CommandStep::Cancel;
        };
        let text = |id: &str, fallback: &str| match values.get(id) {
            Some(DialogValue::Text(text)) => text.trim().to_string(),
            _ => fallback.to_string(),
        };
        let number = |id: &str, fallback: f64| match values.get(id) {
            Some(DialogValue::Number(value)) => *value,
            Some(DialogValue::Text(text)) => {
                text.trim().replace(',', ".").parse().unwrap_or(fallback)
            }
            _ => fallback,
        };
        // `|` separates the fields; it cannot occur in a number or name typed here.
        let clean = |value: String| value.replace('|', "/");
        crate::command_line::dispatch(format!(
            "SPRI_DESIGNAREA_EDIT_APPLY {}|{}|{}|{}|{}|{}",
            clean(self.original.clone()),
            clean(text("number", &self.number)),
            clean(text("label", &self.label)),
            number("density", self.density),
            number("area", self.area_m2),
            clean(text("group", &self.group)),
        ))
    }
}

fn resolve(project: &Project, number: Option<&str>) -> Result<usize, String> {
    match number {
        Some(number) => {
            find(project, number).ok_or_else(|| tf("area.unknown", &[("number", &number)]))
        }
        None => current_index(project).ok_or_else(|| t("area.none").to_string()),
    }
}

/// `SPRI_DESIGNAREA_EDIT [n]`.
fn start_edit(host: &mut dyn HostApi, number: Option<&str>) -> Outcome {
    let project = load(host)?;
    let index = resolve(&project, number)?;
    let area = &project.design_areas[index];
    let units = crate::units::current();
    use crate::units::Quantity;
    crate::interactive::start(
        host,
        Box::new(EditCommand {
            original: area.number.clone(),
            number: area.number.clone(),
            label: area.label.clone(),
            group: area.group.clone(),
            density: units.to_display(Quantity::Density, area.target_density_mm_min),
            area_m2: units.to_display(Quantity::Area, area.area_m2),
            members: area.members.len(),
            pending: true,
        }),
    );
    Ok(())
}

/// `SPRI_DESIGNAREA_EDIT_APPLY original|number|label|density|area` (display units).
fn apply_edit(host: &mut dyn HostApi, payload: &str) -> Outcome {
    let fields: Vec<&str> = payload.split('|').collect();
    // The group is optional (older lines carry five fields).
    let (original, number, label, density, area, group) = match fields[..] {
        [original, number, label, density, area] => (original, number, label, density, area, None),
        [original, number, label, density, area, group] => {
            (original, number, label, density, area, Some(group))
        }
        _ => return Err(format!("malformed edit '{payload}'")),
    };
    let mut project = load(host)?;
    let index =
        find(&project, original).ok_or_else(|| tf("area.unknown", &[("number", &original)]))?;
    let number = number.trim();
    if number.is_empty() {
        return Err(t("area.number_required").to_string());
    }
    if find(&project, number).is_some_and(|other| other != index) {
        return Err(tf("area.number_taken", &[("number", &number)]));
    }
    let units = crate::units::current();
    use crate::units::Quantity;
    let parse = |value: &str, what: &str| -> Result<f64, String> {
        value
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|value| value.is_finite() && *value >= 0.0)
            .ok_or_else(|| tf("area.bad_value", &[("field", &what), ("value", &value)]))
    };
    let density = units.from_display(
        Quantity::Density,
        parse(density, t("area.field.density_short"))?,
    );
    let area_m2 = units.from_display(Quantity::Area, parse(area, t("area.field.area_short"))?);
    let was_current = current_index(&project) == Some(index);
    let renamed = !project.design_areas[index]
        .number
        .trim()
        .eq_ignore_ascii_case(number);
    {
        let target = &mut project.design_areas[index];
        target.number = number.to_string();
        target.label = label.trim().to_string();
        target.target_density_mm_min = density;
        target.area_m2 = area_m2;
        if let Some(group) = group {
            target.group = group.trim().to_string();
        }
    }
    if was_current {
        make_current(&mut project, index);
    }
    save(host, &project)?;
    if renamed {
        // The sprinkler stamps carry the presentation number.
        let members: BTreeSet<EmitterId> = project.design_areas[index]
            .members
            .iter()
            .copied()
            .collect();
        let area_id = project.design_areas[index].id;
        for item in find_stamped_entities(host).map_err(|error| error.to_string())? {
            match item.stamp {
                EntityStamp::Emitter(mut stamp) if members.contains(&stamp.id) => {
                    stamp.design_area_number = Some(number.to_string());
                    write_stamp(host, item.handle, &EntityStamp::Emitter(stamp))
                        .map_err(|error| error.to_string())?;
                }
                // The boundary carries the number too.
                EntityStamp::Area(mut stamp) if stamp.id == area_id => {
                    stamp.number = Some(number.to_string());
                    write_stamp(host, item.handle, &EntityStamp::Area(stamp))
                        .map_err(|error| error.to_string())?;
                }
                _ => {}
            }
        }
    }
    host.push_info(&tf("area.saved", &[("number", &number)]));
    Ok(())
}

/// Confirmation dialog before deleting an area.
pub struct DeleteCommand {
    /// Area number, or the group name when `group`.
    number: String,
    members: usize,
    pending: bool,
    /// Delete every area of the group `number`.
    group: bool,
}

impl InteractiveCommand for DeleteCommand {
    fn prompt(&self) -> String {
        if self.group {
            return tf("area.group_delete_title", &[("group", &self.number)]);
        }
        tf("area.delete_prompt", &[("number", &self.number)])
    }

    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }

    fn on_enter(&mut self) -> CommandStep {
        CommandStep::NeedPoint
    }

    fn modal_dialog(&self) -> Option<DialogDef> {
        self.pending.then(|| {
            let (title, question) = if self.group {
                (
                    tf("area.group_delete_title", &[("group", &self.number)]),
                    tf(
                        "area.group_delete_question",
                        &[("group", &self.number), ("count", &self.members)],
                    ),
                )
            } else {
                (
                    tf("area.delete_title", &[("number", &self.number)]),
                    tf(
                        "area.delete_question",
                        &[("number", &self.number), ("count", &self.members)],
                    ),
                )
            };
            DialogDef::new(title)
                .submit_label(t("area.delete_button"))
                .cancel_label(t("common.cancel"))
                .with_control(DialogControl::InfoText {
                    text: question,
                    align_h: None,
                })
        })
    }

    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        self.pending = false;
        match response {
            DialogResponse::Submitted(_) if self.group => crate::command_line::dispatch(format!(
                "SPRI_DESIGNAREA_GROUP_DELETE_APPLY {}",
                self.number
            )),
            DialogResponse::Submitted(_) => crate::command_line::dispatch(format!(
                "SPRI_DESIGNAREA_DELETE_APPLY {}",
                self.number
            )),
            DialogResponse::Cancelled => CommandStep::Cancel,
        }
    }
}

/// `SPRI_DESIGNAREA_DELETE [n]`.
fn start_delete(host: &mut dyn HostApi, number: Option<&str>) -> Outcome {
    let project = load(host)?;
    let index = resolve(&project, number)?;
    let area = &project.design_areas[index];
    crate::interactive::start(
        host,
        Box::new(DeleteCommand {
            number: area.number.clone(),
            members: area.members.len(),
            pending: true,
            group: false,
        }),
    );
    Ok(())
}

/// `SPRI_DESIGNAREA_DELETE_APPLY n`.
fn apply_delete(host: &mut dyn HostApi, number: &str) -> Outcome {
    let mut project = load(host)?;
    let index = find(&project, number).ok_or_else(|| tf("area.unknown", &[("number", &number)]))?;
    let area = delete(&mut project, index);
    let released = release(host, &project, std::slice::from_ref(&area))?;
    host.push_info(&tf(
        "area.deleted",
        &[("number", &area.number), ("count", &released)],
    ));
    Ok(())
}

/// Save `project` (the areas already removed), take the removed areas' sprinklers out of them
/// and drop their boundary stamps, then redraw. Returns the number of released sprinklers.
fn release(
    host: &mut dyn HostApi,
    project: &Project,
    removed: &[DesignArea],
) -> Result<usize, String> {
    let members: BTreeSet<EmitterId> = removed
        .iter()
        .flat_map(|area| area.members.iter().copied())
        .collect();
    let ids: BTreeSet<DesignAreaId> = removed.iter().map(|area| area.id).collect();
    save(host, project)?;
    for item in find_stamped_entities(host).map_err(|error| error.to_string())? {
        match item.stamp {
            EntityStamp::Emitter(mut stamp) if members.contains(&stamp.id) => {
                stamp.design_area_number = first_area_of(project, stamp.id)
                    .map(|i| project.design_areas[i].number.trim().to_string());
                write_stamp(host, item.handle, &EntityStamp::Emitter(stamp))
                    .map_err(|error| error.to_string())?;
            }
            // A boundary polyline stamped for a removed area is no longer an area boundary.
            EntityStamp::Area(stamp) if ids.contains(&stamp.id) => {
                let _ = crate::persist::remove_stamp(host, item.handle);
            }
            _ => {}
        }
    }
    show(host, project)?;
    crate::features::floors::refresh_visibility(host, project)?;
    Ok(members.len())
}

// -------------------------------------------------------------------------------------------------
// Groups (`Group` level): hide/show and delete a whole group
// -------------------------------------------------------------------------------------------------

/// `Project::legacy` key of the hidden group names.
pub const HIDDEN_GROUPS_KEY: &str = "ocs.hidden_groups";

/// The hidden group names.
pub fn hidden_groups(project: &Project) -> BTreeSet<String> {
    project
        .legacy
        .get(HIDDEN_GROUPS_KEY)
        .and_then(|value| serde_json::from_value::<Vec<String>>(value.clone()).ok())
        .unwrap_or_default()
        .into_iter()
        .collect()
}

/// The sprinklers of the areas of hidden groups (not drawn).
pub fn hidden_by_group(project: &Project) -> BTreeSet<EmitterId> {
    let hidden = hidden_groups(project);
    project
        .design_areas
        .iter()
        .filter(|area| hidden.contains(area.group.trim()))
        .flat_map(|area| area.members.iter().copied())
        .collect()
}

fn group_areas(project: &Project, group: &str) -> Vec<usize> {
    let group = group.trim();
    (0..project.design_areas.len())
        .filter(|&index| !group.is_empty() && project.design_areas[index].group.trim() == group)
        .collect()
}

/// `SPRI_DESIGNAREA_GROUP_HIDE|SHOW group`.
fn set_group_visible(host: &mut dyn HostApi, group: &str, visible: bool) -> Outcome {
    let mut project = load(host)?;
    let group = group.trim();
    if group_areas(&project, group).is_empty() {
        return Err(tf("area.group_unknown", &[("group", &group)]));
    }
    let mut hidden = hidden_groups(&project);
    if visible {
        hidden.remove(group);
    } else {
        hidden.insert(group.to_string());
    }
    if hidden.is_empty() {
        project.legacy.remove(HIDDEN_GROUPS_KEY);
    } else {
        project.legacy.insert(
            HIDDEN_GROUPS_KEY.to_string(),
            serde_json::json!(hidden.iter().collect::<Vec<_>>()),
        );
    }
    save(host, &project)?;
    crate::features::floors::refresh_visibility(host, &project)?;
    let key = if visible {
        "area.group_shown"
    } else {
        "area.group_hidden"
    };
    host.push_info(&tf(key, &[("group", &group)]));
    Ok(())
}

/// `SPRI_DESIGNAREA_GROUP_DELETE group`: confirm first.
fn start_group_delete(host: &mut dyn HostApi, group: &str) -> Outcome {
    let project = load(host)?;
    let group = group.trim();
    let areas = group_areas(&project, group);
    if areas.is_empty() {
        return Err(tf("area.group_unknown", &[("group", &group)]));
    }
    crate::interactive::start(
        host,
        Box::new(DeleteCommand {
            number: group.to_string(),
            members: areas.len(),
            pending: true,
            group: true,
        }),
    );
    Ok(())
}

/// `SPRI_DESIGNAREA_GROUP_DELETE_APPLY group`: delete every area of the group.
fn apply_group_delete(host: &mut dyn HostApi, group: &str) -> Outcome {
    let mut project = load(host)?;
    let group = group.trim();
    let mut removed = Vec::new();
    while let Some(&index) = group_areas(&project, group).first() {
        removed.push(delete(&mut project, index));
    }
    if removed.is_empty() {
        return Err(tf("area.group_unknown", &[("group", &group)]));
    }
    let mut hidden = hidden_groups(&project);
    if hidden.remove(group) {
        project.legacy.insert(
            HIDDEN_GROUPS_KEY.to_string(),
            serde_json::json!(hidden.iter().collect::<Vec<_>>()),
        );
    }
    let released = release(host, &project, &removed)?;
    host.push_info(&tf(
        "area.group_deleted",
        &[
            ("group", &group),
            ("areas", &removed.len()),
            ("count", &released),
        ],
    ));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use spri_model::network::Emitter;
    use spri_model::NodeId;

    fn project_with(sprinklers: usize) -> (Project, Vec<EmitterId>) {
        let mut project = Project::new();
        project.header.design_density_mm_min = 5.0;
        project.header.design_area_m2 = 144.0;
        let node = NodeId::new();
        let ids = (0..sprinklers)
            .map(|i| {
                let emitter = Emitter::new(
                    EmitterId::new(),
                    format!("S{i}"),
                    EmitterKind::Sprinkler,
                    node,
                );
                let id = emitter.id;
                project.network.insert_emitter(emitter);
                id
            })
            .collect();
        (project, ids)
    }

    #[test]
    fn create_makes_the_new_area_current_with_the_project_defaults() {
        let (mut project, _) = project_with(0);
        assert_eq!(next_number(&project), "1");
        let first = create(&mut project, "1");
        assert_eq!(current_index(&project), Some(first));
        assert_eq!(project.design_areas[first].area_m2, 144.0);
        assert_eq!(project.design_areas[first].target_density_mm_min, 5.0);
        let number = next_number(&project);
        let second = create(&mut project, &number);
        assert_eq!(project.design_areas[second].number, "2");
        assert_eq!(current_index(&project), Some(second));
        assert_ne!(
            project.design_areas[first].column,
            project.design_areas[second].column
        );
    }

    #[test]
    fn toggling_adds_removes_and_shares_between_areas() {
        let (mut project, ids) = project_with(3);
        let a = create(&mut project, "1");
        let b = create(&mut project, "2");
        assert_eq!(toggle(&mut project, a, ids[0]), Toggle::Added);
        assert_eq!(toggle(&mut project, a, ids[1]), Toggle::Added);
        assert_eq!(project.design_areas[a].sprinkler_count, 2);
        assert_eq!(
            project.network.emitters[&ids[0]].design_area,
            Some(project.design_areas[a].id)
        );
        // Clicking a member again removes it.
        assert_eq!(toggle(&mut project, a, ids[1]), Toggle::Removed);
        assert_eq!(project.design_areas[a].members, vec![ids[0]]);
        assert_eq!(project.network.emitters[&ids[1]].design_area, None);
        // A sprinkler of area 1 picked for area 2 is in both.
        assert_eq!(toggle(&mut project, b, ids[0]), Toggle::Added);
        assert_eq!(project.design_areas[a].members, vec![ids[0]]);
        assert_eq!(project.design_areas[b].members, vec![ids[0]]);
        assert_eq!(project.design_areas[a].sprinkler_count, 1);
        // Leaving area 2 keeps it in area 1.
        assert_eq!(toggle(&mut project, b, ids[0]), Toggle::Removed);
        assert_eq!(
            project.network.emitters[&ids[0]].design_area,
            Some(project.design_areas[a].id)
        );
    }

    #[test]
    fn deleting_the_current_area_makes_the_first_remaining_one_current() {
        let (mut project, ids) = project_with(2);
        let a = create(&mut project, "1");
        let b = create(&mut project, "2");
        toggle(&mut project, b, ids[0]);
        assert_eq!(current_index(&project), Some(b));
        let removed = delete(&mut project, b);
        assert_eq!(removed.number, "2");
        assert_eq!(project.design_areas.len(), 1);
        assert_eq!(
            current(&project).map(|area| area.number.as_str()),
            Some("1")
        );
        assert_eq!(project.network.emitters[&ids[0]].design_area, None);
        let _ = a;
        // Deleting the last area leaves no current area.
        delete(&mut project, 0);
        assert!(current(&project).is_none());
        assert!(project.header.active_area_number.is_empty());
    }

    #[test]
    fn find_ignores_case_and_spaces() {
        let (mut project, _) = project_with(0);
        create(&mut project, "Gang 1");
        assert_eq!(find(&project, " gang 1 "), Some(0));
        assert_eq!(find(&project, "2"), None);
    }
}
