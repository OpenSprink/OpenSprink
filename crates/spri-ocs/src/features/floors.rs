//! Floors (`efloors`, Etagenverwaltung): named floors with a description and a visible
//! flag; every plugin element can belong to one floor, and a hidden floor's elements are not
//! drawn (the OPM `CurveFloor` / `FloorVisibility` properties).
//!
//! | Command | What it does |
//! |---|---|
//! | `SPRI_FLOORS` | The floor manager: list, name, description, visible; New, Delete, Make current, Assign elements…. |
//! | `SPRI_FLOORS_APPLY` | Store the edited floors (one token payload) and update the drawing's visibility. |
//! | `SPRI_FLOOR_ASSIGN name` | Pick elements (click or window) and put them on floor `name`; Enter ends. |
//!
//! The element's floor is the `floor` key of its stamp; elements without a floor are always
//! drawn. The calculation does not use floors.

use std::collections::HashMap;

use ocs_plugin_api::dialog::{
    DialogActionResponse, DialogControl, DialogDef, DialogEvent, DialogResponse, DialogRow,
    DialogValue, TextStyle,
};
use ocs_plugin_api::host::{CommandStep, Handle, HostApi, InteractiveCommand};
use spri_model::{Floor, Project};

use super::{Feature, Group, Tool};
use crate::i18n::{t, tf};
use crate::persist::{
    find_stamped_entities, load_project, read_stamp, save_project, write_stamp, EntityStamp,
};

/// Stamp key of the element's floor.
pub const FLOOR_KEY: &str = "floor";

thread_local! {
    // The drawing's current floor, cached for stamp writes (set on drawing sync and on apply).
    static CURRENT: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
}

/// Remember the drawing's current floor (empty = none).
pub fn set_current(name: &str) {
    CURRENT.with(|current| *current.borrow_mut() = name.to_string());
}

/// `stamp` with the current floor added, when there is a current floor and the stamp has no
/// floor yet; `None` when nothing changes.
pub(crate) fn with_current_floor(stamp: &EntityStamp) -> Option<EntityStamp> {
    let floor = CURRENT.with(|current| current.borrow().clone());
    if floor.is_empty() || extra_of(stamp)?.contains_key(FLOOR_KEY) {
        return None;
    }
    let mut stamp = stamp.clone();
    extra_mut(&mut stamp)?.insert(FLOOR_KEY.to_string(), floor);
    Some(stamp)
}

/// Feature registration (ribbon group Project).
pub static FEATURE: Feature = Feature {
    name: "floors",
    commands: &[
        "SPRI_FLOORS",
        "SPRI_FLOORS_APPLY",
        "SPRI_FLOOR_ASSIGN",
        "SPRI_FLOOR_ASSIGN_PICK",
    ],
    dispatch,
    tools: &[Tool {
        group: Group::Project,
        command: "SPRI_FLOORS",
        label: "ribbon.floors",
        icon: include_bytes!("../../icons/floors.svg"),
        large: false,
    }],
};

fn dispatch(host: &mut dyn HostApi, cmd: &str) -> bool {
    let (name, rest) = match cmd.split_once(char::is_whitespace) {
        Some((name, rest)) => (name, rest.trim()),
        None => (cmd.trim(), ""),
    };
    let outcome = match name {
        "SPRI_FLOORS" => load(host).map(|project| {
            crate::interactive::start(host, Box::new(FloorsWindow::new(&project)));
        }),
        "SPRI_FLOORS_APPLY" => apply(host, rest),
        "SPRI_FLOOR_ASSIGN" => {
            crate::interactive::start(
                host,
                Box::new(AssignPick {
                    floor: rest.to_string(),
                }),
            );
            Ok(())
        }
        "SPRI_FLOOR_ASSIGN_PICK" => assign(host, rest),
        _ => return false,
    };
    if let Err(error) = outcome {
        host.push_error(&format!("{name}: {error}"));
    }
    true
}

fn load(host: &mut dyn HostApi) -> Result<Project, String> {
    match load_project(host) {
        Ok(Some(project)) => Ok(project),
        Ok(None) => Ok(Project::new()),
        Err(error) => Err(error.to_string()),
    }
}

/// `name|description|visible` per floor, `;`-separated, then `#current`. The payload is one
/// command-line token (`command_line`), so `|`, `;` and `#` are replaced in names.
fn encode(floors: &[Floor], current: &str) -> String {
    let clean = |text: &str| text.replace(['|', ';', '#'], "/");
    let list: Vec<String> = floors
        .iter()
        .map(|floor| {
            format!(
                "{}|{}|{}",
                clean(&floor.name),
                clean(&floor.description),
                u8::from(floor.visible)
            )
        })
        .collect();
    format!("{}#{}", list.join(";"), clean(current))
}

fn decode(payload: &str) -> (Vec<Floor>, String) {
    let (list, current) = payload.rsplit_once('#').unwrap_or((payload, ""));
    let floors = list
        .split(';')
        .filter(|item| !item.trim().is_empty())
        .map(|item| {
            let mut fields = item.split('|');
            Floor {
                name: fields.next().unwrap_or("").trim().to_string(),
                description: fields.next().unwrap_or("").trim().to_string(),
                visible: fields.next().map_or(true, |flag| flag.trim() != "0"),
            }
        })
        .filter(|floor| !floor.name.is_empty())
        .collect();
    (floors, current.trim().to_string())
}

/// `SPRI_FLOORS_APPLY payload`: store the floors, drop the floor of elements on a deleted floor,
/// update visibility.
fn apply(host: &mut dyn HostApi, payload: &str) -> Result<(), String> {
    let (floors, current) = decode(payload);
    let mut project = load(host)?;
    project.floors = floors;
    project.current_floor = if project.floors.iter().any(|floor| floor.name == current) {
        current
    } else {
        String::new()
    };
    save_project(host, &project).map_err(|error| error.to_string())?;
    set_current(&project.current_floor);
    let (hidden, shown) = refresh_visibility(host, &project)?;
    host.push_info(&tf(
        "floors.saved",
        &[
            ("count", &project.floors.len()),
            ("hidden", &hidden),
            ("shown", &shown),
        ],
    ));
    Ok(())
}

/// Hide the elements of invisible floors and the sprinklers of hidden design-area groups, show all
/// others, and clear the floor of elements
/// whose floor no longer exists. Returns (hidden, shown) element counts.
pub fn refresh_visibility(
    host: &mut dyn HostApi,
    project: &Project,
) -> Result<(usize, usize), String> {
    let stamped = find_stamped_entities(host).map_err(|error| error.to_string())?;
    let by_group = crate::features::design_area::hidden_by_group(project);
    let (mut hidden, mut shown) = (0, 0);
    for item in stamped {
        let Some(extra) = extra_of(&item.stamp) else {
            continue;
        };
        let floor = extra.get(FLOOR_KEY).cloned();
        if let Some(name) = floor.as_deref() {
            if !project.floors.iter().any(|floor| floor.name == name) {
                let mut stamp = item.stamp.clone();
                if let Some(extra) = extra_mut(&mut stamp) {
                    extra.remove(FLOOR_KEY);
                }
                write_stamp(host, item.handle, &stamp).map_err(|error| error.to_string())?;
            }
        }
        let floor_visible = floor
            .as_deref()
            .and_then(|name| project.floors.iter().find(|floor| floor.name == name))
            .map_or(true, |floor| floor.visible);
        let group_visible = match &item.stamp {
            EntityStamp::Emitter(stamp) => !by_group.contains(&stamp.id),
            _ => true,
        };
        let visible = floor_visible && group_visible;
        let Some(mut entity) = host.document().get_entity(item.handle).cloned() else {
            continue;
        };
        if entity.common().invisible == visible {
            entity.common_mut().invisible = !visible;
            host.update_entity(entity);
        }
        if visible {
            shown += 1;
        } else {
            hidden += 1;
        }
    }
    Ok((hidden, shown))
}

fn extra_of(stamp: &EntityStamp) -> Option<&std::collections::BTreeMap<String, String>> {
    Some(match stamp {
        EntityStamp::Pipe(stamp) => &stamp.extra,
        EntityStamp::Emitter(stamp) => &stamp.extra,
        EntityStamp::Valve(stamp) => &stamp.extra,
        EntityStamp::Supply(stamp) => &stamp.extra,
        EntityStamp::Pump(stamp) => &stamp.extra,
        _ => return None,
    })
}

fn extra_mut(stamp: &mut EntityStamp) -> Option<&mut std::collections::BTreeMap<String, String>> {
    Some(match stamp {
        EntityStamp::Pipe(stamp) => &mut stamp.extra,
        EntityStamp::Emitter(stamp) => &mut stamp.extra,
        EntityStamp::Valve(stamp) => &mut stamp.extra,
        EntityStamp::Supply(stamp) => &mut stamp.extra,
        EntityStamp::Pump(stamp) => &mut stamp.extra,
        _ => return None,
    })
}

/// `SPRI_FLOOR_ASSIGN_PICK floor|h,h…`: put the picked elements on `floor` (empty = no floor),
/// then pick again.
fn assign(host: &mut dyn HostApi, payload: &str) -> Result<(), String> {
    let (floor, list) = payload.split_once('|').unwrap_or((payload, ""));
    let project = load(host)?;
    if !floor.is_empty() && !project.floors.iter().any(|known| known.name == floor) {
        return Err(tf("floors.unknown", &[("floor", &floor)]));
    }
    let mut count = 0usize;
    for token in list.split(',') {
        let Ok(value) = token.trim().parse::<u64>() else {
            continue;
        };
        let handle = Handle::new(value);
        let Ok(Some(mut stamp)) = read_stamp(host, handle) else {
            continue;
        };
        let Some(extra) = extra_mut(&mut stamp) else {
            continue;
        };
        if floor.is_empty() {
            extra.remove(FLOOR_KEY);
        } else {
            extra.insert(FLOOR_KEY.to_string(), floor.to_string());
        }
        write_stamp(host, handle, &stamp).map_err(|error| error.to_string())?;
        count += 1;
    }
    refresh_visibility(host, &project)?;
    host.push_info(&tf(
        "floors.assigned",
        &[("count", &count), ("floor", &floor)],
    ));
    crate::interactive::start(
        host,
        Box::new(AssignPick {
            floor: floor.to_string(),
        }),
    );
    Ok(())
}

/// Pick loop of `SPRI_FLOOR_ASSIGN`.
struct AssignPick {
    floor: String,
}

impl InteractiveCommand for AssignPick {
    fn prompt(&self) -> String {
        tf("floors.pick_prompt", &[("floor", &self.floor)])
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

    fn on_selection_complete(&mut self, handles: Vec<Handle>) -> CommandStep {
        if handles.is_empty() {
            return CommandStep::NeedPoint;
        }
        let list = handles
            .iter()
            .map(|handle| handle.value().to_string())
            .collect::<Vec<_>>()
            .join(",");
        crate::command_line::dispatch(format!("SPRI_FLOOR_ASSIGN_PICK {}|{list}", self.floor))
    }

    fn on_enter(&mut self) -> CommandStep {
        CommandStep::Done
    }
}

/// The floor manager window.
pub struct FloorsWindow {
    floors: Vec<Floor>,
    current: String,
    selected: usize,
    /// Command to run after OK (Assign elements…).
    then: Option<String>,
    error: Option<String>,
    /// OK was accepted: no dialog any more (OCS asks for the dialog again after a response).
    done: bool,
}

impl FloorsWindow {
    /// The window over `project`'s floors.
    pub fn new(project: &Project) -> Self {
        let selected = project
            .floors
            .iter()
            .position(|floor| floor.name == project.current_floor)
            .unwrap_or(0);
        Self {
            floors: project.floors.clone(),
            current: project.current_floor.clone(),
            selected,
            then: None,
            error: None,
            done: false,
        }
    }

    /// Take the typed name/description/visible of the selected floor.
    fn read(&mut self, values: &HashMap<String, DialogValue>) {
        let Some(floor) = self.floors.get_mut(self.selected) else {
            return;
        };
        if let Some(DialogValue::Text(name)) = values.get("name") {
            let name = name.trim();
            if !name.is_empty() && name != floor.name {
                if self.current == floor.name {
                    self.current = name.to_string();
                }
                floor.name = name.to_string();
            }
        }
        if let Some(DialogValue::Text(description)) = values.get("description") {
            floor.description = description.trim().to_string();
        }
        if let Some(DialogValue::Bool(visible)) = values.get("visible") {
            floor.visible = *visible;
        }
    }

    fn unique_name(&self) -> String {
        (1..)
            .map(|n| tf("floors.default_name", &[("n", &n)]))
            .find(|name| !self.floors.iter().any(|floor| &floor.name == name))
            .unwrap_or_default()
    }

    fn names_unique(&self) -> bool {
        let mut names: Vec<&str> = self
            .floors
            .iter()
            .map(|floor| floor.name.as_str())
            .collect();
        names.sort_unstable();
        names.windows(2).all(|pair| pair[0] != pair[1])
    }

    /// The dialog.
    pub fn dialog(&self) -> DialogDef {
        let mut dialog = DialogDef::new(t("floors.title"))
            .width(560.0)
            .submit_label(t("common.ok"))
            .cancel_label(t("common.cancel"));
        if let Some(error) = &self.error {
            dialog = dialog.with_control(DialogControl::StyledText {
                text: error.clone(),
                style: TextStyle::Danger,
                align_h: None,
            });
        }
        if self.floors.is_empty() {
            dialog = dialog.with_control(DialogControl::InfoText {
                text: t("floors.none").to_string(),
                align_h: None,
            });
        } else {
            dialog = dialog.with_control(DialogControl::Choice {
                id: "floor".to_string(),
                label: t("floors.floor").to_string(),
                options: self
                    .floors
                    .iter()
                    .map(|floor| {
                        let mut label = floor.name.clone();
                        if floor.name == self.current {
                            label.push_str(&format!(" ({})", t("floors.current")));
                        }
                        if !floor.visible {
                            label.push_str(&format!(" · {}", t("floors.hidden")));
                        }
                        label
                    })
                    .collect(),
                default_index: self.selected.min(self.floors.len() - 1),
            });
            let floor = &self.floors[self.selected.min(self.floors.len() - 1)];
            dialog = dialog
                .with_control(DialogControl::Text {
                    id: "name".to_string(),
                    label: t("floors.name").to_string(),
                    default: floor.name.clone(),
                })
                .with_control(DialogControl::Text {
                    id: "description".to_string(),
                    label: t("floors.description").to_string(),
                    default: floor.description.clone(),
                })
                .with_control(DialogControl::Checkbox {
                    id: "visible".to_string(),
                    label: t("floors.visible").to_string(),
                    default: floor.visible,
                });
        }
        let button = |id: &str, key: &'static str| DialogControl::Button {
            id: id.to_string(),
            label: t(key).to_string(),
            action: None,
            align_h: None,
            width: None,
        };
        let mut buttons = vec![button("new", "floors.new")];
        if !self.floors.is_empty() {
            buttons.push(button("delete", "floors.delete"));
            buttons.push(button("current", "floors.make_current"));
            buttons.push(button("assign", "floors.assign"));
        }
        dialog
            .with_row(DialogRow::new(buttons))
            .with_control(DialogControl::InfoText {
                text: t("floors.hint").to_string(),
                align_h: None,
            })
    }

    fn handle_event(&mut self, event: &DialogEvent) -> Option<DialogActionResponse> {
        let values = &event.current_values;
        match event.control_id.as_str() {
            "floor" => {
                self.read(values);
                if let Some(DialogValue::Choice { index, .. }) = values.get("floor") {
                    self.selected = *index;
                }
            }
            "new" => {
                self.read(values);
                self.floors.push(Floor {
                    name: self.unique_name(),
                    description: String::new(),
                    visible: true,
                });
                self.selected = self.floors.len() - 1;
            }
            "delete" => {
                if self.selected < self.floors.len() {
                    let removed = self.floors.remove(self.selected);
                    if removed.name == self.current {
                        self.current.clear();
                    }
                    self.selected = self.selected.saturating_sub(1);
                }
            }
            "current" => {
                self.read(values);
                if let Some(floor) = self.floors.get(self.selected) {
                    self.current = floor.name.clone();
                }
            }
            "assign" => {
                self.read(values);
                let floor = self.floors.get(self.selected)?.name.clone();
                self.then = Some(crate::command_line::line("SPRI_FLOOR_ASSIGN", floor));
                return Some(DialogActionResponse::Submit);
            }
            _ => return None,
        }
        self.error = None;
        Some(DialogActionResponse::ReplaceDialog(Box::new(self.dialog())))
    }
}

impl InteractiveCommand for FloorsWindow {
    fn prompt(&self) -> String {
        t("floors.title").to_string()
    }

    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }

    fn on_enter(&mut self) -> CommandStep {
        CommandStep::NeedPoint
    }

    fn modal_dialog(&self) -> Option<DialogDef> {
        (!self.done).then(|| self.dialog())
    }

    fn on_dialog_action(&mut self, event: DialogEvent) -> DialogActionResponse {
        self.handle_event(&event)
            .unwrap_or(DialogActionResponse::None)
    }

    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        let DialogResponse::Submitted(values) = response else {
            return CommandStep::Cancel;
        };
        self.read(&values);
        if !self.names_unique() {
            self.error = Some(t("floors.names_unique").to_string());
            self.then = None;
            return CommandStep::NeedPoint;
        }
        self.done = true;
        let mut script =
            crate::command_line::line("SPRI_FLOORS_APPLY", encode(&self.floors, &self.current));
        if let Some(then) = self.then.take() {
            script.push('\n');
            script.push_str(&then);
        }
        CommandStep::Dispatch(script)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn floor_payload_round_trips() {
        let floors = vec![
            Floor {
                name: "EG".into(),
                description: "Ground floor".into(),
                visible: true,
            },
            Floor {
                name: "OG 1".into(),
                description: String::new(),
                visible: false,
            },
        ];
        let (back, current) = decode(&encode(&floors, "OG 1"));
        assert_eq!(back, floors);
        assert_eq!(current, "OG 1");
    }

    #[test]
    fn the_window_creates_names_and_refuses_duplicates() {
        let mut window = FloorsWindow::new(&Project::new());
        let click = |id: &str| DialogEvent {
            control_id: id.to_string(),
            action: "click".to_string(),
            value: None,
            current_values: HashMap::new(),
        };
        assert!(window.handle_event(&click("new")).is_some());
        assert!(window.handle_event(&click("new")).is_some());
        assert_eq!(window.floors.len(), 2);
        assert_ne!(window.floors[0].name, window.floors[1].name);
        let mut values = HashMap::new();
        values.insert(
            "name".to_string(),
            DialogValue::Text(window.floors[0].name.clone()),
        );
        assert!(matches!(
            window.on_dialog_response(DialogResponse::Submitted(values)),
            CommandStep::NeedPoint
        ));
        assert!(window.error.is_some());
    }

    #[test]
    fn ok_ends_the_dialog() {
        // OCS asks for the dialog again after a response; a dialog that stays makes OK look
        // like it reopened the window.
        let mut window = FloorsWindow::new(&Project::new());
        let step = window.on_dialog_response(DialogResponse::Submitted(HashMap::new()));
        assert!(matches!(step, CommandStep::Dispatch(_)));
        assert!(window.modal_dialog().is_none());
    }
}
