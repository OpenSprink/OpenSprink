//! Company records (Firmendaten, `SPRI_COMPANYCAT`).
//!
//! The company record list supports New / Copy / Delete,
//! and each record has a name, street, city and type. The record is a
//! **copy source** only: choosing a company in the project dialog copies its
//! lines into [`ProjectHeader`](spri_model::ProjectHeader), so a project stays
//! self-contained and the cover prints the same on a PC without the library.
//!
//! Storage follows the pump catalog
//! ([`super::pump_catalog`]): native JSON in
//! `~/.config/OpenSprink/companies.json`, created empty on first use. The
//! company logo is deliberately not stored yet.
//!
//! Dialogs are non-blocking, so every step is an [`InteractiveCommand`]; the
//! list, add/edit and delete dialogs dispatch the next `SPRI_COMPANYCAT_*`
//! command and `SPRI_COMPANYCAT_APPLY` mutates the file and reopens the list.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};
use ocs_plugin_api::host::{CommandStep, HostApi, InteractiveCommand};
use serde::{Deserialize, Serialize};

use crate::i18n::{t, tf};

use super::{Feature, Group, Tool};

/// User catalog path relative to `$HOME`.
pub const USER_CATALOG_RELATIVE: &str = ".config/OpenSprink/companies.json";

/// JSON schema version of the company catalog.
pub const SCHEMA_VERSION: u32 = 1;

/// The company-record feature (ribbon group **Catalogs (Kataloge)**).
pub static FEATURE: Feature = Feature {
    name: "company_catalog",
    commands: &[
        "SPRI_COMPANYCAT",
        "SPRI_COMPANYCAT_ADD",
        "SPRI_COMPANYCAT_EDIT",
        "SPRI_COMPANYCAT_COPY",
        "SPRI_COMPANYCAT_DELETE",
        "SPRI_COMPANYCAT_APPLY",
    ],
    dispatch,
    tools: &[Tool {
        group: Group::Catalogs,
        command: "SPRI_COMPANYCAT",
        label: "ribbon.companycat",
        icon: include_bytes!("../../icons/company.svg"),
        large: false,
    }],
};

// ---------------------------------------------------------------------------
// Records and catalog
// ---------------------------------------------------------------------------

/// Kind of company record (`Type` combo of S6-04).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum CompanyType {
    /// Installer (Errichter); the S6-04 default.
    #[default]
    Installer,
    /// Planner / designer (Planer).
    Planner,
    /// Operator / client (Betreiber).
    Operator,
    /// Any other company (Sonstige).
    Other,
}

impl CompanyType {
    /// Every type in dialog order; index equals [`Self::index`].
    pub const ALL: [CompanyType; 4] = [
        CompanyType::Installer,
        CompanyType::Planner,
        CompanyType::Operator,
        CompanyType::Other,
    ];

    /// Catalog key of the type label.
    pub fn label_key(self) -> &'static str {
        match self {
            CompanyType::Installer => "ccat.type_installer",
            CompanyType::Planner => "ccat.type_planner",
            CompanyType::Operator => "ccat.type_operator",
            CompanyType::Other => "ccat.type_other",
        }
    }

    /// Localised label.
    pub fn label(self) -> &'static str {
        t(self.label_key())
    }

    /// Dialog index (0…3).
    pub fn index(self) -> usize {
        match self {
            CompanyType::Installer => 0,
            CompanyType::Planner => 1,
            CompanyType::Operator => 2,
            CompanyType::Other => 3,
        }
    }

    /// Type for a dialog index; out-of-range keeps [`CompanyType::Installer`].
    pub fn from_index(index: usize) -> Self {
        Self::ALL.get(index).copied().unwrap_or_default()
    }
}

/// One company record (`Company Name` group of S6-04).
///
/// Lines 1…3 are the same three address lines the cover prints for the
/// installer/operator block.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Company {
    /// Stable record id (`c-0001`), language neutral.
    pub id: String,
    /// Company name (line 1).
    pub name: String,
    /// Street (line 2).
    #[serde(default)]
    pub street: String,
    /// City (line 3).
    #[serde(default)]
    pub city: String,
    /// Record type (default installer, S6-04).
    #[serde(default)]
    pub kind: CompanyType,
}

impl Company {
    /// New record with the given id and lines.
    pub fn new(
        id: impl Into<String>,
        name: impl Into<String>,
        street: impl Into<String>,
        city: impl Into<String>,
        kind: CompanyType,
    ) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            street: street.into(),
            city: city.into(),
            kind,
        }
    }

    /// Address lines 1…3 as copied into a project header.
    pub fn lines(&self) -> [&str; 3] {
        [&self.name, &self.street, &self.city]
    }

    /// List label (`id — name (type)`); unnamed records stay recognisable.
    pub fn label(&self) -> String {
        let name = if self.name.trim().is_empty() {
            t("ccat.unnamed")
        } else {
            self.name.as_str()
        };
        format!("{} — {name} ({})", self.id, self.kind.label())
    }
}

/// The user's company library.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompanyCatalog {
    /// JSON schema version.
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    /// Records in list order.
    #[serde(default)]
    pub companies: Vec<Company>,
}

fn default_schema_version() -> u32 {
    SCHEMA_VERSION
}

impl Default for CompanyCatalog {
    fn default() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            companies: Vec::new(),
        }
    }
}

impl CompanyCatalog {
    /// Empty catalog at the current schema version.
    pub fn new() -> Self {
        Self::default()
    }

    /// Pretty JSON, the native catalog file format.
    pub fn to_json(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string_pretty(self)
    }

    /// Parse native JSON; unknown fields are ignored, missing ones default.
    pub fn from_json(json: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(json)
    }

    /// Record at `index`.
    pub fn get(&self, index: usize) -> Option<&Company> {
        self.companies.get(index)
    }

    /// Record with `id`.
    pub fn get_by_id(&self, id: &str) -> Option<&Company> {
        self.companies.iter().find(|company| company.id == id)
    }

    /// Next free `c-NNNN` id.
    pub fn next_id(&self) -> String {
        let highest = self
            .companies
            .iter()
            .filter_map(|company| company.id.strip_prefix("c-"))
            .filter_map(|number| number.parse::<u32>().ok())
            .max()
            .unwrap_or(0);
        format!("c-{:04}", highest.saturating_add(1))
    }

    /// Insert or replace one record, validating it first.
    ///
    /// # Errors
    /// A message key when the name is empty, a line contains a newline, or
    /// the id is empty/duplicated by a different record.
    pub fn upsert(&mut self, draft: &CompanyDraft) -> Result<Company, String> {
        let company = company_from_draft(self, draft)?;
        match draft.id.as_deref() {
            Some(id) => {
                let Some(existing) = self.companies.iter_mut().find(|entry| entry.id == id) else {
                    return Err(tf("ccat.company_is_gone", &[("id", &id)]));
                };
                *existing = company.clone();
            }
            None => self.companies.push(company.clone()),
        }
        Ok(company)
    }

    /// Copy the record at `index` under a new id; returns the copy.
    ///
    /// # Errors
    /// A message key when `index` does not name a record.
    pub fn copy_entry(&mut self, index: usize) -> Result<Company, String> {
        let source = self
            .companies
            .get(index)
            .cloned()
            .ok_or_else(|| tf("ccat.company_is_gone", &[("id", &(index + 1))]))?;
        let copy = Company {
            id: self.next_id(),
            ..source
        };
        self.companies.push(copy.clone());
        Ok(copy)
    }

    /// Delete the record at `index`; returns the removed record.
    ///
    /// # Errors
    /// A message key when `index` does not name a record.
    pub fn remove(&mut self, index: usize) -> Result<Company, String> {
        if index >= self.companies.len() {
            return Err(tf("ccat.company_is_gone", &[("id", &(index + 1))]));
        }
        Ok(self.companies.remove(index))
    }
}

/// Editable fields of one company record.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CompanyDraft {
    /// Existing id, or `None` for a new record.
    pub id: Option<String>,
    /// Name (line 1).
    pub name: String,
    /// Street (line 2).
    pub street: String,
    /// City (line 3).
    pub city: String,
    /// Record type.
    pub kind: CompanyType,
}

impl CompanyDraft {
    /// Blank draft for a new record (type installer, S6-04 default).
    pub fn new() -> Self {
        Self::default()
    }

    /// Draft from an existing record.
    pub fn from_company(company: &Company) -> Self {
        Self {
            id: Some(company.id.clone()),
            name: company.name.clone(),
            street: company.street.clone(),
            city: company.city.clone(),
            kind: company.kind,
        }
    }
}

fn company_from_draft(catalog: &CompanyCatalog, draft: &CompanyDraft) -> Result<Company, String> {
    let name = draft.name.trim();
    if name.is_empty() {
        return Err(t("ccat.the_company_name_must_not").to_string());
    }
    for (label, value) in [
        (t("ccat.company_name"), draft.name.as_str()),
        (t("ccat.street"), draft.street.as_str()),
        (t("ccat.city"), draft.city.as_str()),
    ] {
        if value.contains(['\n', '\r']) {
            return Err(tf("ccat.a_line_must_be_a", &[("label", &label)]));
        }
    }
    let id = match draft.id.as_deref() {
        Some(id) if !id.trim().is_empty() => id.to_string(),
        _ => catalog.next_id(),
    };
    if catalog
        .companies
        .iter()
        .any(|company| company.id == id && draft.id.as_deref() != Some(id.as_str()))
    {
        return Err(tf("ccat.id_is_already_used", &[("id", &id)]));
    }
    Ok(Company::new(
        id,
        name,
        draft.street.trim(),
        draft.city.trim(),
        draft.kind,
    ))
}

// ---------------------------------------------------------------------------
// Storage
// ---------------------------------------------------------------------------

/// `$HOME/.config/OpenSprink/companies.json`, or `None` when no home
/// directory is known.
pub fn user_catalog_path() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(|home| catalog_path_for_home(Path::new(&home)))
}

/// Catalog path for an explicit home directory (tests avoid mutating the
/// process environment).
pub fn catalog_path_for_home(home: &Path) -> PathBuf {
    home.join(USER_CATALOG_RELATIVE)
}

/// Read a user catalog, treating a missing file as an empty catalog.
pub fn load_catalog(path: &Path) -> Result<CompanyCatalog, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => CompanyCatalog::from_json(&text).map_err(|error| error.to_string()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(CompanyCatalog::new()),
        Err(error) => Err(tf(
            "ccat.cannot_read",
            &[("display", &path.display()), ("error", &error)],
        )),
    }
}

/// Write the catalog as native JSON, creating parent directories.
pub fn save_catalog(path: &Path, catalog: &CompanyCatalog) -> Result<(), String> {
    create_parent(path)?;
    let text = catalog.to_json().map_err(|error| error.to_string())?;
    std::fs::write(path, text).map_err(|error| {
        tf(
            "ccat.cannot_write",
            &[("display", &path.display()), ("error", &error)],
        )
    })
}

/// Load the user catalog, creating an empty JSON file on first use.
pub fn load_or_create_user_catalog() -> Result<(PathBuf, CompanyCatalog), String> {
    let path =
        user_catalog_path().ok_or_else(|| t("ccat.cannot_locate_the_user_catalog").to_string())?;
    let existed = path.is_file();
    let catalog = load_catalog(&path)?;
    if !existed {
        save_catalog(&path, &catalog)?;
    }
    Ok((path, catalog))
}

/// Best-effort user catalog for read-only consumers (the project dialog).
/// A missing or unreadable file yields an empty catalog.
pub fn load_user_catalog() -> CompanyCatalog {
    user_catalog_path()
        .and_then(|path| load_catalog(&path).ok())
        .unwrap_or_default()
}

fn create_parent(path: &Path) -> Result<(), String> {
    let Some(parent) = path.parent() else {
        return Ok(());
    };
    if parent.as_os_str().is_empty() {
        return Ok(());
    }
    std::fs::create_dir_all(parent).map_err(|error| {
        tf(
            "ccat.cannot_create",
            &[("display", &parent.display()), ("error", &error)],
        )
    })
}

// ---------------------------------------------------------------------------
// State between the non-blocking dialogs
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DraftMode {
    Add,
    Edit,
}

fn last_error() -> &'static Mutex<Option<String>> {
    thread_local! {
        // Per thread: the plugin runs on one thread; parallel tests must not share it.
        static ERROR: &'static std::sync::Mutex<Option<String>> =
            Box::leak(Box::new(std::sync::Mutex::new(None)));
    }
    ERROR.with(|cell| *cell)
}

fn set_last_error(message: impl Into<String>) {
    *last_error()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(message.into());
}

fn take_last_error() -> Option<String> {
    last_error()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .take()
}

/// What `SPRI_COMPANYCAT_APPLY` will do.
#[derive(Debug)]
enum Action {
    Upsert(CompanyDraft),
    Delete(usize),
}

fn action_state() -> &'static Mutex<Option<Action>> {
    thread_local! {
        // Per thread: the plugin runs on one thread; parallel tests must not share it.
        static ACTION: &'static std::sync::Mutex<Option<Action>> =
            Box::leak(Box::new(std::sync::Mutex::new(None)));
    }
    ACTION.with(|cell| *cell)
}

fn store_action(action: Action) {
    *action_state()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(action);
}

fn take_action() -> Option<Action> {
    action_state()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .take()
}

// ---------------------------------------------------------------------------
// Command dispatch
// ---------------------------------------------------------------------------

/// Dispatch a `SPRI_COMPANYCAT*` command line.
pub fn dispatch(host: &mut dyn HostApi, cmd: &str) -> bool {
    let mut tokens = cmd.split_whitespace();
    let Some(command) = tokens.next() else {
        return false;
    };
    match command {
        "SPRI_COMPANYCAT" => run_main(host),
        "SPRI_COMPANYCAT_ADD" => run_add(host),
        "SPRI_COMPANYCAT_EDIT" => run_edit(host, tokens.next().and_then(parse_index)),
        "SPRI_COMPANYCAT_COPY" => run_copy(host, tokens.next().and_then(parse_index)),
        "SPRI_COMPANYCAT_DELETE" => run_delete(host, tokens.next().and_then(parse_index)),
        "SPRI_COMPANYCAT_APPLY" => apply_pending(host),
        _ => return false,
    }
    true
}

fn parse_index(token: &str) -> Option<usize> {
    token.parse::<usize>().ok()
}

fn open_catalog(host: &mut dyn HostApi) -> Option<(PathBuf, CompanyCatalog)> {
    match load_or_create_user_catalog() {
        Ok(result) => Some(result),
        Err(error) => {
            host.push_error(&format!("SPRI_COMPANYCAT: {error}"));
            None
        }
    }
}

fn run_main(host: &mut dyn HostApi) {
    let Some((_, catalog)) = open_catalog(host) else {
        return;
    };
    let error = take_last_error();
    crate::interactive::start(
        host,
        Box::new(MainCommand {
            catalog,
            error,
            dialog_pending: true,
            pending_action: None,
        }),
    );
}

fn run_add(host: &mut dyn HostApi) {
    if open_catalog(host).is_none() {
        return;
    }
    let draft = CompanyDraft::new();
    start_draft(host, DraftMode::Add, draft);
}

fn run_edit(host: &mut dyn HostApi, index: Option<usize>) {
    let Some((_, catalog)) = open_catalog(host) else {
        return;
    };
    let Some(index) = index else {
        set_last_error(t("ccat.select_a_company_to_edit"));
        run_main(host);
        return;
    };
    let Some(company) = catalog.get(index) else {
        set_last_error(tf("ccat.company_is_gone", &[("id", &(index + 1))]));
        run_main(host);
        return;
    };
    let draft = CompanyDraft::from_company(company);
    start_draft(host, DraftMode::Edit, draft);
}

fn start_draft(host: &mut dyn HostApi, mode: DraftMode, draft: CompanyDraft) {
    let error = take_last_error();
    crate::interactive::start(
        host,
        Box::new(DraftCommand {
            mode,
            draft,
            error,
            dialog_pending: true,
        }),
    );
}

fn run_copy(host: &mut dyn HostApi, index: Option<usize>) {
    let Some((path, mut catalog)) = open_catalog(host) else {
        return;
    };
    let Some(index) = index else {
        set_last_error(t("ccat.select_a_company_to_copy"));
        run_main(host);
        return;
    };
    match catalog.copy_entry(index) {
        Ok(copy) => match save_catalog(&path, &catalog) {
            Ok(()) => host.push_info(&tf(
                "ccat.copied_company_record",
                &[
                    ("id", &copy.id),
                    ("name", &copy.name),
                    ("display", &path.display()),
                ],
            )),
            Err(error) => host.push_error(&format!("SPRI_COMPANYCAT: {error}")),
        },
        Err(error) => host.push_error(&format!("SPRI_COMPANYCAT: {error}")),
    }
    run_main(host);
}

fn run_delete(host: &mut dyn HostApi, index: Option<usize>) {
    let Some((_, catalog)) = open_catalog(host) else {
        return;
    };
    let Some(index) = index else {
        set_last_error(t("ccat.select_a_company_to_delete"));
        run_main(host);
        return;
    };
    let Some(company) = catalog.get(index).cloned() else {
        set_last_error(tf("ccat.company_is_gone", &[("id", &(index + 1))]));
        run_main(host);
        return;
    };
    let error = take_last_error();
    crate::interactive::start(
        host,
        Box::new(ConfirmDeleteCommand {
            company,
            index,
            error,
            dialog_pending: true,
        }),
    );
}

fn apply_pending(host: &mut dyn HostApi) {
    let Some(action) = take_action() else {
        host.push_info(t("ccat.no_pending_company_change"));
        run_main(host);
        return;
    };
    let Some((path, mut catalog)) = open_catalog(host) else {
        return;
    };
    let result = match action {
        Action::Upsert(draft) => catalog.upsert(&draft),
        Action::Delete(index) => catalog.remove(index),
    };
    match result {
        Ok(company) => match save_catalog(&path, &catalog) {
            Ok(()) => host.push_info(&tf(
                "ccat.saved_company_records",
                &[
                    ("id", &company.id),
                    ("name", &company.name),
                    ("count", &catalog.companies.len()),
                    ("display", &path.display()),
                ],
            )),
            Err(error) => host.push_error(&format!("SPRI_COMPANYCAT: {error}")),
        },
        Err(error) => {
            host.push_error(&format!("SPRI_COMPANYCAT: {error}"));
            set_last_error(error);
        }
    }
    run_main(host);
}

// ---------------------------------------------------------------------------
// Dialogs
// ---------------------------------------------------------------------------

/// Main company-list dialog (S6-04 left column + operation).
pub fn main_dialog(catalog: &CompanyCatalog, error: Option<&str>) -> DialogDef {
    let mut dialog = DialogDef::new(t("ccat.title")).width(700.0);
    if let Some(error) = error {
        dialog = dialog.with_control(DialogControl::InfoText {
            text: format!("⚠ {error}"),
            align_h: None,
        });
    }
    dialog = dialog.with_control(DialogControl::InfoText {
        text: tf(
            "ccat.companies_in_the_user",
            &[("count", &catalog.companies.len())],
        ),
        align_h: None,
    });
    dialog = dialog.with_control(DialogControl::Table {
        id: "list".to_string(),
        label: Some(t("ccat.companies").to_string()),
        headers: vec![
            "ID".to_string(),
            t("ccat.company_name").to_string(),
            t("ccat.street").to_string(),
            t("ccat.city").to_string(),
            t("ccat.type").to_string(),
        ],
        rows: catalog
            .companies
            .iter()
            .map(|company| {
                vec![
                    company.id.clone(),
                    company.name.clone(),
                    company.street.clone(),
                    company.city.clone(),
                    company.kind.label().to_string(),
                ]
            })
            .collect(),
        allow_add: false,
        allow_delete: false,
    });
    let mut options = vec![t("ccat.select_a_company").to_string()];
    options.extend(catalog.companies.iter().map(Company::label));
    dialog = dialog.with_control(DialogControl::Choice {
        id: "company".to_string(),
        label: t("ccat.selected_company").to_string(),
        options,
        default_index: 0,
    });
    let button = |index: usize, key: &'static str| DialogControl::Button {
        id: format!("act_{index}"),
        label: t(key).to_string(),
        action: None,
        align_h: None,
        width: None,
    };
    dialog = dialog
        .with_row(ocs_plugin_api::dialog::DialogRow::new(vec![
            button(0, "ccat.add_company"),
            button(1, "ccat.edit_company"),
            button(2, "ccat.copy_company"),
            button(3, "ccat.delete_company"),
        ]))
        .submit_label(t("ccat.close"))
        .cancel_label(t("ccat.close"));
    dialog.with_control(DialogControl::InfoText {
        text: t("ccat.edit_copy_and_delete").to_string(),
        align_h: None,
    })
}

fn draft_dialog(mode: DraftMode, draft: &CompanyDraft, error: Option<&str>) -> DialogDef {
    let title = match mode {
        DraftMode::Add => t("ccat.add_company"),
        DraftMode::Edit => t("ccat.edit_company"),
    };
    let mut dialog = DialogDef::new(title).width(620.0);
    if let Some(error) = error {
        dialog = dialog.with_control(DialogControl::InfoText {
            text: format!("⚠ {error}"),
            align_h: None,
        });
    }
    dialog = dialog.with_control(DialogControl::Text {
        id: "name".to_string(),
        label: t("ccat.company_name").to_string(),
        default: draft.name.clone(),
    });
    dialog = dialog.with_control(DialogControl::Text {
        id: "street".to_string(),
        label: t("ccat.street").to_string(),
        default: draft.street.clone(),
    });
    dialog = dialog.with_control(DialogControl::Text {
        id: "city".to_string(),
        label: t("ccat.city").to_string(),
        default: draft.city.clone(),
    });
    dialog.with_control(DialogControl::Choice {
        id: "type".to_string(),
        label: t("ccat.type").to_string(),
        options: CompanyType::ALL
            .iter()
            .map(|kind| kind.label().to_string())
            .collect(),
        default_index: draft.kind.index(),
    })
}

fn delete_dialog(company: &Company, error: Option<&str>) -> DialogDef {
    let mut dialog = DialogDef::new(t("ccat.delete_company")).width(520.0);
    if let Some(error) = error {
        dialog = dialog.with_control(DialogControl::InfoText {
            text: format!("⚠ {error}"),
            align_h: None,
        });
    }
    dialog = dialog
        .with_control(DialogControl::InfoText {
            text: tf(
                "ccat.delete_company_named",
                &[("id", &company.id), ("name", &company.name)],
            ),
            align_h: None,
        })
        .submit_label(t("ccat.delete"));
    dialog
}

// ---------------------------------------------------------------------------
// Dialog value parsing
// ---------------------------------------------------------------------------

fn text_value<'a>(values: &'a HashMap<String, DialogValue>, id: &str) -> Option<&'a str> {
    match values.get(id) {
        Some(DialogValue::Text(text)) => Some(text.as_str()),
        _ => None,
    }
}

fn choice_value(values: &HashMap<String, DialogValue>, id: &str) -> Option<usize> {
    match values.get(id) {
        Some(DialogValue::Choice { index, .. }) => Some(*index),
        _ => None,
    }
}

/// Apply a submitted add/edit dialog on top of `fallback`.
pub fn draft_from_values(
    values: &HashMap<String, DialogValue>,
    fallback: &CompanyDraft,
) -> CompanyDraft {
    CompanyDraft {
        id: fallback.id.clone(),
        name: text_value(values, "name")
            .map(str::to_string)
            .unwrap_or_else(|| fallback.name.clone()),
        street: text_value(values, "street")
            .map(str::to_string)
            .unwrap_or_else(|| fallback.street.clone()),
        city: text_value(values, "city")
            .map(str::to_string)
            .unwrap_or_else(|| fallback.city.clone()),
        kind: choice_value(values, "type")
            .map(CompanyType::from_index)
            .unwrap_or(fallback.kind),
    }
}

/// Operation selected in [`main_dialog`] (`0` new … `3` delete).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListAction {
    /// New record.
    Add,
    /// Edit the selected record.
    Edit,
    /// Copy the selected record.
    Copy,
    /// Delete the selected record.
    Delete,
}

/// Read the operation and selected record index from the main dialog.
pub fn list_choice(values: &HashMap<String, DialogValue>) -> (ListAction, usize) {
    let action = match choice_value(values, "action").unwrap_or(0) {
        1 => ListAction::Edit,
        2 => ListAction::Copy,
        3 => ListAction::Delete,
        _ => ListAction::Add,
    };
    (action, choice_value(values, "company").unwrap_or(0))
}

// ---------------------------------------------------------------------------
// Interactive commands
// ---------------------------------------------------------------------------

struct MainCommand {
    catalog: CompanyCatalog,
    error: Option<String>,
    dialog_pending: bool,
    /// The action button pressed (0 add, 1 edit, 2 copy, 3 delete).
    pending_action: Option<usize>,
}

impl InteractiveCommand for MainCommand {
    fn prompt(&self) -> String {
        t("ccat.company_records").to_string()
    }

    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }

    fn on_enter(&mut self) -> CommandStep {
        CommandStep::Cancel
    }

    fn modal_dialog(&self) -> Option<DialogDef> {
        if !self.dialog_pending {
            return None;
        }
        Some(main_dialog(&self.catalog, self.error.as_deref()))
    }

    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        self.dialog_pending = false;
        match response {
            DialogResponse::Cancelled => CommandStep::Cancel,
            DialogResponse::Submitted(mut values) => {
                // The pressed button names the action; OK alone closes the list.
                let Some(pressed) = self.pending_action.take() else {
                    if !values.contains_key("action") {
                        return CommandStep::Done;
                    }
                    let (action, index) = list_choice(&values);
                    return self.dispatch(action, index);
                };
                values.insert(
                    "action".to_string(),
                    DialogValue::Choice {
                        index: pressed,
                        text: String::new(),
                    },
                );
                let (action, index) = list_choice(&values);
                self.dispatch(action, index)
            }
        }
    }

    fn on_dialog_action(
        &mut self,
        event: ocs_plugin_api::dialog::DialogEvent,
    ) -> ocs_plugin_api::dialog::DialogActionResponse {
        match event
            .control_id
            .strip_prefix("act_")
            .and_then(|index| index.parse::<usize>().ok())
        {
            Some(index) => {
                self.pending_action = Some(index);
                ocs_plugin_api::dialog::DialogActionResponse::Submit
            }
            None => ocs_plugin_api::dialog::DialogActionResponse::None,
        }
    }
}

impl MainCommand {
    fn dispatch(&self, action: ListAction, index: usize) -> CommandStep {
        if action == ListAction::Add {
            return crate::command_line::dispatch("SPRI_COMPANYCAT_ADD");
        }
        if self.catalog.get(index).is_none() {
            set_last_error(t("ccat.select_a_company_first"));
            return crate::command_line::dispatch("SPRI_COMPANYCAT");
        }
        let command = match action {
            ListAction::Add => "SPRI_COMPANYCAT_ADD",
            ListAction::Edit => "SPRI_COMPANYCAT_EDIT",
            ListAction::Copy => "SPRI_COMPANYCAT_COPY",
            ListAction::Delete => "SPRI_COMPANYCAT_DELETE",
        };
        crate::command_line::dispatch(format!("{command} {index}"))
    }
}

struct DraftCommand {
    mode: DraftMode,
    draft: CompanyDraft,
    error: Option<String>,
    dialog_pending: bool,
}

impl InteractiveCommand for DraftCommand {
    fn prompt(&self) -> String {
        match self.mode {
            DraftMode::Add => t("ccat.add_company").to_string(),
            DraftMode::Edit => t("ccat.edit_company").to_string(),
        }
    }

    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }

    fn on_enter(&mut self) -> CommandStep {
        CommandStep::Cancel
    }

    fn modal_dialog(&self) -> Option<DialogDef> {
        if !self.dialog_pending {
            return None;
        }
        Some(draft_dialog(self.mode, &self.draft, self.error.as_deref()))
    }

    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        self.dialog_pending = false;
        match response {
            DialogResponse::Cancelled => crate::command_line::dispatch("SPRI_COMPANYCAT"),
            DialogResponse::Submitted(values) => {
                let draft = draft_from_values(&values, &self.draft);
                store_action(Action::Upsert(draft));
                crate::command_line::dispatch("SPRI_COMPANYCAT_APPLY")
            }
        }
    }
}

struct ConfirmDeleteCommand {
    company: Company,
    index: usize,
    error: Option<String>,
    dialog_pending: bool,
}

impl InteractiveCommand for ConfirmDeleteCommand {
    fn prompt(&self) -> String {
        t("ccat.delete_company").to_string()
    }

    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }

    fn on_enter(&mut self) -> CommandStep {
        CommandStep::Cancel
    }

    fn modal_dialog(&self) -> Option<DialogDef> {
        if !self.dialog_pending {
            return None;
        }
        Some(delete_dialog(&self.company, self.error.as_deref()))
    }

    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        self.dialog_pending = false;
        match response {
            DialogResponse::Cancelled => crate::command_line::dispatch("SPRI_COMPANYCAT"),
            DialogResponse::Submitted(_) => {
                store_action(Action::Delete(self.index));
                crate::command_line::dispatch("SPRI_COMPANYCAT_APPLY")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn catalog() -> CompanyCatalog {
        let mut catalog = CompanyCatalog::new();
        catalog
            .upsert(&CompanyDraft {
                id: None,
                name: "Example Installer Ltd".to_string(),
                street: "Installer Street 1".to_string(),
                city: "22222 Installer City".to_string(),
                kind: CompanyType::Installer,
            })
            .expect("add installer");
        catalog
            .upsert(&CompanyDraft {
                id: None,
                name: "Example Client GmbH".to_string(),
                street: "Client Street 2".to_string(),
                city: "11111 Client City".to_string(),
                kind: CompanyType::Operator,
            })
            .expect("add operator");
        catalog
    }

    #[test]
    fn catalog_round_trips_and_assigns_ids() {
        let catalog = catalog();
        assert_eq!(catalog.companies[0].id, "c-0001");
        assert_eq!(catalog.companies[1].id, "c-0002");
        let json = catalog.to_json().expect("serialize");
        let back = CompanyCatalog::from_json(&json).expect("parse");
        assert_eq!(back, catalog);
    }

    #[test]
    fn copy_gets_a_new_id_and_delete_removes_only_that_record() {
        let mut catalog = catalog();
        let copy = catalog.copy_entry(0).expect("copy");
        assert_eq!(copy.name, "Example Installer Ltd");
        assert_eq!(copy.id, "c-0003");
        assert_eq!(catalog.companies.len(), 3);
        let removed = catalog.remove(0).expect("remove");
        assert_eq!(removed.id, "c-0001");
        assert_eq!(catalog.companies.len(), 2);
        assert!(catalog.get_by_id("c-0001").is_none());
        assert!(catalog.get_by_id("c-0002").is_some());
    }

    #[test]
    fn validation_rejects_an_empty_name_and_multiline_lines() {
        let mut catalog = CompanyCatalog::new();
        let mut draft = CompanyDraft::new();
        draft.name = "  ".to_string();
        assert!(catalog.upsert(&draft).is_err());
        draft.name = "Example".to_string();
        draft.street = "Street\nsecond".to_string();
        assert!(catalog.upsert(&draft).is_err());
        draft.street = "Street 1".to_string();
        assert!(catalog.upsert(&draft).is_ok());
    }

    #[test]
    fn main_dialog_lists_new_copy_and_delete_controls() {
        let dialog = main_dialog(&catalog(), None);
        let ids: Vec<&str> = dialog
            .rows
            .iter()
            .flat_map(|row| row.controls.iter())
            .filter_map(|control| control.id())
            .collect();
        assert_eq!(ids, ["list", "company", "act_0", "act_1", "act_2", "act_3"]);
        assert_eq!(dialog.submit_label, "Close");
    }
}
