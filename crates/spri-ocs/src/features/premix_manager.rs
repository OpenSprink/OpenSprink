//! Premix manager (`SPRI_PREMIX`).
//!
//! One dialog: the premix list (the built-in table, read-only, then the user's own fluids), the
//! selected fluid's density, measured `(γ̇, μ)` points, fitted power law and a log–log chart.
//! New, Copy, Edit and Delete work on user fluids, stored in
//! `~/.config/OpenSprink/premix.json`; shipped fluids are copied to be changed. The project
//! dialog's premix choice lists the same fluids, and the project keeps its own fitted copy
//! (`PremixRef`), so editing the library never changes a calculated project.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use ocs_plugin_api::dialog::{
    DialogActionResponse, DialogControl, DialogDef, DialogEvent, DialogResponse, DialogRow,
    DialogValue, TextStyle,
};
use ocs_plugin_api::host::{CommandStep, HostApi, InteractiveCommand};
use serde::{Deserialize, Serialize};
use spri_model::{PremixFluid, PremixPoint};

use super::curve_svg::rheology_chart;
use super::{Feature, Group, Tool};
use crate::i18n::{t, tf};

/// User library path relative to `$HOME`.
pub const USER_LIBRARY_RELATIVE: &str = ".config/OpenSprink/premix.json";

/// First id of a user fluid (the built-in table uses small ids).
pub const FIRST_USER_ID: u32 = 10_000;

/// Feature registration (ribbon group Catalogs).
pub static FEATURE: Feature = Feature {
    name: "premix_manager",
    commands: &["SPRI_PREMIX"],
    dispatch,
    tools: &[Tool {
        group: Group::Catalogs,
        command: "SPRI_PREMIX",
        label: "ribbon.premix",
        icon: include_bytes!("../../icons/premix.svg"),
        large: false,
    }],
};

/// The user's premix fluids.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct UserPremixLibrary {
    /// File format version.
    #[serde(default = "version_one")]
    pub version: u32,
    /// The fluids, ids from [`FIRST_USER_ID`].
    #[serde(default)]
    pub fluids: Vec<PremixFluid>,
}

fn version_one() -> u32 {
    1
}

/// `$HOME/.config/OpenSprink/premix.json`.
pub fn user_library_path() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(|home| Path::new(&home).join(USER_LIBRARY_RELATIVE))
}

/// Read a library; a missing file is an empty library.
pub fn load_library(path: &Path) -> Result<UserPremixLibrary, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => serde_json::from_str(&text).map_err(|error| {
            tf(
                "premix.cannot_read",
                &[("file", &path.display()), ("error", &error)],
            )
        }),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            Ok(UserPremixLibrary::default())
        }
        Err(error) => Err(tf(
            "premix.cannot_read",
            &[("file", &path.display()), ("error", &error)],
        )),
    }
}

/// Write a library, creating the folder.
pub fn save_library(path: &Path, library: &UserPremixLibrary) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    let text = serde_json::to_string_pretty(library).map_err(|error| error.to_string())?;
    std::fs::write(path, text).map_err(|error| {
        tf(
            "premix.cannot_write",
            &[("file", &path.display()), ("error", &error)],
        )
    })
}

/// The user library, or empty when it cannot be read (read-only consumers).
pub fn load_user_library() -> UserPremixLibrary {
    user_library_path()
        .and_then(|path| load_library(&path).ok())
        .unwrap_or_default()
}

/// Every selectable fluid: the shipped table, then the user's fluids.
pub fn all_fluids() -> Vec<PremixFluid> {
    all_fluids_with(&load_user_library())
}

/// [`all_fluids`] for an explicit user library.
pub fn all_fluids_with(library: &UserPremixLibrary) -> Vec<PremixFluid> {
    spri_catalog::premix::shipped_premix_fluids()
        .iter()
        .cloned()
        .chain(library.fluids.iter().cloned())
        .collect()
}

fn is_user(id: u32) -> bool {
    id >= FIRST_USER_ID
}

fn next_id(library: &UserPremixLibrary) -> u32 {
    library
        .fluids
        .iter()
        .map(|fluid| fluid.id + 1)
        .max()
        .unwrap_or(FIRST_USER_ID)
        .max(FIRST_USER_ID)
}

fn dispatch(host: &mut dyn HostApi, cmd: &str) -> bool {
    if cmd.split_whitespace().next() != Some("SPRI_PREMIX") {
        return false;
    }
    let Some(path) = user_library_path() else {
        host.push_error(t("premix.no_home"));
        return true;
    };
    match load_library(&path) {
        Ok(library) => crate::interactive::start(host, Box::new(PremixCommand::new(path, library))),
        Err(error) => host.push_error(&format!("SPRI_PREMIX: {error}")),
    }
    true
}

/// The edit page's values as typed.
#[derive(Debug, Clone, PartialEq)]
struct Form {
    /// Id of the edited user fluid; `None` for a new fluid or a copy.
    id: Option<u32>,
    name: String,
    density: f64,
    /// `(γ̇ 1/s, μ mPa·s)` rows as typed.
    rows: Vec<Vec<String>>,
}

impl Form {
    fn from_fluid(fluid: &PremixFluid, id: Option<u32>, name: String) -> Self {
        Self {
            id,
            name,
            density: fluid.density_kg_m3,
            rows: fluid
                .points
                .iter()
                .map(|point| {
                    vec![
                        number_text(point.shear_rate_1_s),
                        number_text(point.dynamic_viscosity_pa_s * 1000.0),
                    ]
                })
                .collect(),
        }
    }

    fn read(&mut self, values: &HashMap<String, DialogValue>) {
        if let Some(DialogValue::Text(name)) = values.get("name") {
            self.name = name.clone();
        }
        if let Some(DialogValue::Number(density)) = values.get("density") {
            self.density = *density;
        }
        if let Some(DialogValue::Table(rows)) = values.get("points") {
            self.rows = rows.clone();
        }
    }

    /// Rows that parse as two positive numbers, `(γ̇, μ mPa·s)`.
    fn points_mpa(&self) -> Vec<(f64, f64)> {
        self.rows
            .iter()
            .filter_map(|row| {
                let rate = crate::units::parse_number(row.first()?)?;
                let mu = crate::units::parse_number(row.get(1)?)?;
                (rate.is_finite() && mu.is_finite() && rate > 0.0 && mu > 0.0).then_some((rate, mu))
            })
            .collect()
    }

    /// The fluid the form describes, checked by the power-law fit.
    fn fluid(&self, id: u32) -> Result<PremixFluid, String> {
        let name = self.name.trim();
        if name.is_empty() {
            return Err(t("premix.name_required").to_string());
        }
        if !(self.density.is_finite() && self.density > 0.0) {
            return Err(t("premix.density_positive").to_string());
        }
        let typed = self
            .rows
            .iter()
            .filter(|row| row.iter().any(|cell| !cell.trim().is_empty()))
            .count();
        let points = self.points_mpa();
        if points.len() != typed {
            return Err(t("premix.points_positive").to_string());
        }
        let fluid = PremixFluid {
            id,
            name: name.to_string(),
            density_kg_m3: self.density,
            points: points
                .iter()
                .map(|(rate, mu)| PremixPoint::new(*rate, mu / 1000.0))
                .collect(),
        };
        fluid.power_law_fit().map_err(|error| error.to_string())?;
        Ok(fluid)
    }
}

fn number_text(value: f64) -> String {
    let text = format!("{value:.4}");
    text.trim_end_matches('0').trim_end_matches('.').to_string()
}

#[derive(Debug, Clone, PartialEq)]
enum Page {
    Browse,
    Edit(Box<Form>),
    Delete(u32),
}

/// The premix manager window.
pub struct PremixCommand {
    path: PathBuf,
    library: UserPremixLibrary,
    selected: u32,
    page: Page,
    status: Option<(String, bool)>,
}

impl PremixCommand {
    /// The window over the library stored at `path`.
    pub fn new(path: PathBuf, library: UserPremixLibrary) -> Self {
        let selected = all_fluids_with(&library)
            .first()
            .map(|fluid| fluid.id)
            .unwrap_or(0);
        Self {
            path,
            library,
            selected,
            page: Page::Browse,
            status: None,
        }
    }

    fn fluids(&self) -> Vec<PremixFluid> {
        all_fluids_with(&self.library)
    }

    fn selected_fluid(&self) -> Option<PremixFluid> {
        let fluids = self.fluids();
        fluids
            .iter()
            .find(|fluid| fluid.id == self.selected)
            .or(fluids.first())
            .cloned()
    }

    /// The dialog of the current page.
    pub fn dialog(&self) -> DialogDef {
        let mut dialog = match &self.page {
            Page::Browse => self.browse_dialog(),
            Page::Edit(form) => edit_dialog(form),
            Page::Delete(id) => self.delete_dialog(*id),
        };
        if let Some((text, error)) = &self.status {
            dialog.rows.insert(
                0,
                DialogRow::single(DialogControl::StyledText {
                    text: text.clone(),
                    style: if *error {
                        TextStyle::Danger
                    } else {
                        TextStyle::Success
                    },
                    align_h: None,
                }),
            );
        }
        dialog
    }

    fn browse_dialog(&self) -> DialogDef {
        let fluids = self.fluids();
        let shown = self.selected_fluid();
        let mut dialog = DialogDef::new(t("premix.title"))
            .width(720.0)
            .submit_label(t("premix.close"))
            .cancel_label("");
        dialog = dialog.with_control(DialogControl::Choice {
            id: "fluid".to_string(),
            label: t("premix.fluid").to_string(),
            options: fluids
                .iter()
                .map(|fluid| {
                    if is_user(fluid.id) {
                        tf("premix.user_label", &[("name", &fluid.name)])
                    } else {
                        fluid.name.clone()
                    }
                })
                .collect(),
            default_index: shown
                .as_ref()
                .and_then(|shown| fluids.iter().position(|fluid| fluid.id == shown.id))
                .unwrap_or(0),
        });
        let mut buttons = vec![button("new", t("premix.new"))];
        if let Some(fluid) = &shown {
            dialog = dialog.with_control(DialogControl::StyledText {
                text: fluid.name.clone(),
                style: TextStyle::Heading,
                align_h: None,
            });
            let fit = fluid.power_law_fit().ok();
            let line = match &fit {
                Some(fit) => tf(
                    "premix.details",
                    &[
                        ("density", &format!("{:.1}", fluid.density_kg_m3)),
                        ("points", &fluid.points.len()),
                        ("n", &format!("{:.3}", fit.flow_index_n)),
                        ("k", &format!("{:.1}", fit.consistency_pa_s_n * 1000.0)),
                        ("r2", &format!("{:.4}", fit.r_squared)),
                    ],
                ),
                None => tf(
                    "premix.details_no_fit",
                    &[
                        ("density", &format!("{:.1}", fluid.density_kg_m3)),
                        ("points", &fluid.points.len()),
                    ],
                ),
            };
            dialog = dialog.with_control(DialogControl::InfoText {
                text: line,
                align_h: None,
            });
            if !is_user(fluid.id) {
                dialog = dialog.with_control(DialogControl::InfoText {
                    text: t("premix.shipped_read_only").to_string(),
                    align_h: None,
                });
            }
            let points: Vec<(f64, f64)> = fluid
                .points
                .iter()
                .map(|point| (point.shear_rate_1_s, point.dynamic_viscosity_pa_s * 1000.0))
                .collect();
            dialog = dialog.with_control(DialogControl::Svg {
                id: "chart".to_string(),
                svg: rheology_chart(
                    &points,
                    fit.map(|fit| (fit.consistency_pa_s_n * 1000.0, fit.flow_index_n)),
                ),
                height: Some(240.0),
            });
            dialog = dialog.with_control(points_table(
                Form::from_fluid(fluid, None, String::new()).rows,
                false,
            ));
            buttons.push(button("copy", t("premix.copy")));
            if is_user(fluid.id) {
                buttons.push(button("edit", t("premix.edit")));
                buttons.push(button("delete", t("premix.delete")));
            }
        }
        dialog.with_row(DialogRow::new(buttons))
    }

    fn delete_dialog(&self, id: u32) -> DialogDef {
        let name = self
            .library
            .fluids
            .iter()
            .find(|fluid| fluid.id == id)
            .map(|fluid| fluid.name.clone())
            .unwrap_or_default();
        DialogDef::new(t("premix.delete_title"))
            .width(520.0)
            .submit_label(t("premix.delete_confirm"))
            .cancel_label(t("premix.back"))
            .with_control(DialogControl::StyledText {
                text: tf("premix.delete_question", &[("name", &name)]),
                style: TextStyle::Warning,
                align_h: None,
            })
    }

    fn save(&mut self, form: &Form) -> bool {
        let id = form.id.unwrap_or_else(|| next_id(&self.library));
        let fluid = match form.fluid(id) {
            Ok(fluid) => fluid,
            Err(error) => {
                self.status = Some((error, true));
                return false;
            }
        };
        let mut library = self.library.clone();
        match library.fluids.iter_mut().find(|other| other.id == id) {
            Some(existing) => *existing = fluid.clone(),
            None => library.fluids.push(fluid.clone()),
        }
        if let Err(error) = save_library(&self.path, &library) {
            self.status = Some((error, true));
            return false;
        }
        self.library = library;
        self.selected = id;
        self.status = Some((tf("premix.saved", &[("name", &fluid.name)]), false));
        self.page = Page::Browse;
        true
    }

    fn delete(&mut self, id: u32) {
        let mut library = self.library.clone();
        library.fluids.retain(|fluid| fluid.id != id);
        match save_library(&self.path, &library) {
            Ok(()) => {
                self.library = library;
                self.selected = self.fluids().first().map(|fluid| fluid.id).unwrap_or(0);
                self.status = Some((t("premix.deleted").to_string(), false));
            }
            Err(error) => self.status = Some((error, true)),
        }
        self.page = Page::Browse;
    }

    /// A choice or button in the open dialog; whether the dialog must be rebuilt.
    pub fn handle_event(&mut self, event: &DialogEvent) -> bool {
        let values = &event.current_values;
        match &mut self.page {
            Page::Browse => {
                if let Some(DialogValue::Choice { index, .. }) = values.get("fluid") {
                    if let Some(fluid) = self.fluids().get(*index) {
                        self.selected = fluid.id;
                    }
                }
                self.status = None;
                let Some(fluid) = self.selected_fluid() else {
                    if event.control_id == "new" {
                        self.page = Page::Edit(Box::new(new_form()));
                    }
                    return true;
                };
                match event.control_id.as_str() {
                    "fluid" => {}
                    "new" => self.page = Page::Edit(Box::new(new_form())),
                    "copy" => {
                        let name = tf("premix.copy_of", &[("name", &fluid.name)]);
                        self.page = Page::Edit(Box::new(Form::from_fluid(&fluid, None, name)));
                    }
                    "edit" if is_user(fluid.id) => {
                        let name = fluid.name.clone();
                        self.page =
                            Page::Edit(Box::new(Form::from_fluid(&fluid, Some(fluid.id), name)));
                    }
                    "delete" if is_user(fluid.id) => self.page = Page::Delete(fluid.id),
                    _ => return false,
                }
                true
            }
            Page::Edit(form) => {
                form.read(values);
                matches!(event.control_id.as_str(), "redraw" | "points")
            }
            Page::Delete(_) => false,
        }
    }

    /// OK/Cancel; whether the window closes.
    pub fn handle_response(&mut self, response: DialogResponse) -> bool {
        match (self.page.clone(), response) {
            (Page::Browse, _) => true,
            (_, DialogResponse::Cancelled) => {
                self.status = None;
                self.page = Page::Browse;
                false
            }
            (Page::Edit(mut form), DialogResponse::Submitted(values)) => {
                form.read(&values);
                if !self.save(&form) {
                    self.page = Page::Edit(form);
                }
                false
            }
            (Page::Delete(id), DialogResponse::Submitted(_)) => {
                self.delete(id);
                false
            }
        }
    }
}

impl InteractiveCommand for PremixCommand {
    fn prompt(&self) -> String {
        t("premix.title").to_string()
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
        Some(self.dialog())
    }

    fn on_dialog_action(&mut self, event: DialogEvent) -> DialogActionResponse {
        if self.handle_event(&event) {
            DialogActionResponse::ReplaceDialog(Box::new(self.dialog()))
        } else {
            DialogActionResponse::None
        }
    }

    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        if self.handle_response(response) {
            CommandStep::Done
        } else {
            CommandStep::NeedPoint
        }
    }
}

fn new_form() -> Form {
    Form {
        id: None,
        name: String::new(),
        density: 1000.0,
        rows: vec![
            vec!["10".into(), "50".into()],
            vec!["100".into(), "20".into()],
            vec!["1000".into(), "8".into()],
        ],
    }
}

fn edit_dialog(form: &Form) -> DialogDef {
    let title = if form.id.is_some() {
        t("premix.edit_title")
    } else {
        t("premix.new_title")
    };
    let points = form.points_mpa();
    let fit = PremixFluid {
        id: 0,
        name: String::new(),
        density_kg_m3: form.density,
        points: points
            .iter()
            .map(|(rate, mu)| PremixPoint::new(*rate, mu / 1000.0))
            .collect(),
    }
    .power_law_fit()
    .ok();
    DialogDef::new(title)
        .width(720.0)
        .submit_label(t("premix.save"))
        .cancel_label(t("premix.back"))
        .with_control(DialogControl::Text {
            id: "name".to_string(),
            label: t("premix.name").to_string(),
            default: form.name.clone(),
        })
        .with_control(DialogControl::Number {
            id: "density".to_string(),
            label: t("premix.density").to_string(),
            default: form.density,
            min: Some(0.0),
            max: None,
            step: Some(1.0),
        })
        .with_control(DialogControl::Svg {
            id: "chart".to_string(),
            svg: rheology_chart(
                &points,
                fit.map(|fit| (fit.consistency_pa_s_n * 1000.0, fit.flow_index_n)),
            ),
            height: Some(240.0),
        })
        .with_control(points_table(form.rows.clone(), true))
        .with_row(DialogRow::new(vec![button("redraw", t("premix.redraw"))]))
        .with_control(DialogControl::InfoText {
            text: t("premix.edit_hint").to_string(),
            align_h: None,
        })
}

fn points_table(rows: Vec<Vec<String>>, editable: bool) -> DialogControl {
    DialogControl::Table {
        id: "points".to_string(),
        label: Some(t("premix.points").to_string()),
        headers: vec!["γ̇ (1/s)".to_string(), "μ (mPa·s)".to_string()],
        rows,
        allow_add: editable,
        allow_delete: editable,
    }
}

fn button(id: &str, label: &str) -> DialogControl {
    DialogControl::Button {
        id: id.to_string(),
        label: label.to_string(),
        action: None,
        align_h: None,
        width: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn command(tag: &str) -> PremixCommand {
        let dir = std::env::temp_dir().join(format!("spri-premix-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        PremixCommand::new(dir.join("library.json"), UserPremixLibrary::default())
    }

    fn click(id: &str, values: HashMap<String, DialogValue>) -> DialogEvent {
        DialogEvent {
            control_id: id.to_string(),
            action: "click".to_string(),
            value: None,
            current_values: values,
        }
    }

    #[test]
    fn shipped_fluids_are_listed_read_only_with_a_chart() {
        let command = command("browse");
        let text = format!("{:?}", command.dialog());
        assert!(text.contains("Svg") && text.contains("copy"));
        assert!(
            !text.contains("\"edit\""),
            "shipped fluids cannot be edited"
        );
    }

    #[test]
    fn copy_saves_a_user_fluid_that_can_be_edited_and_deleted() {
        let mut command = command("copy");
        assert!(command.handle_event(&click("copy", HashMap::new())));
        let Page::Edit(form) = command.page.clone() else {
            panic!("edit page");
        };
        assert_eq!(form.id, None);
        let mut values = HashMap::new();
        values.insert("name".to_string(), DialogValue::Text("My foam 3%".into()));
        assert!(!command.handle_response(DialogResponse::Submitted(values)));
        assert_eq!(command.page, Page::Browse);
        let stored = load_library(&command.path).expect("stored");
        assert_eq!(stored.fluids.len(), 1);
        assert_eq!(stored.fluids[0].id, FIRST_USER_ID);
        assert_eq!(stored.fluids[0].name, "My foam 3%");
        // It is selectable everywhere the shipped fluids are.
        assert!(all_fluids_with(&stored)
            .iter()
            .any(|fluid| fluid.name == "My foam 3%"));
        // Edit and delete appear for it.
        let text = format!("{:?}", command.dialog());
        assert!(text.contains("\"edit\"") && text.contains("\"delete\""));
        assert!(command.handle_event(&click("delete", HashMap::new())));
        assert!(!command.handle_response(DialogResponse::Submitted(HashMap::new())));
        assert!(load_library(&command.path)
            .expect("stored")
            .fluids
            .is_empty());
    }

    #[test]
    fn a_bad_point_is_refused_and_the_typed_rows_stay() {
        let mut command = command("bad");
        assert!(command.handle_event(&click("new", HashMap::new())));
        let mut values = HashMap::new();
        values.insert("name".to_string(), DialogValue::Text("X".into()));
        values.insert(
            "points".to_string(),
            DialogValue::Table(vec![
                vec!["10".into(), "-5".into()],
                vec!["100".into(), "4".into()],
            ]),
        );
        assert!(!command.handle_response(DialogResponse::Submitted(values)));
        let Page::Edit(form) = &command.page else {
            panic!("still editing");
        };
        assert_eq!(form.rows[0][1], "-5");
        assert!(command.status.as_ref().is_some_and(|(_, error)| *error));
    }
}
