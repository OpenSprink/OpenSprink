//! Equivalent-length table manager (Äquivalentlängentabellen-Verwaltung,
//! `SPRI_AEQUIVAL`).
//!
//! The dialog manages the **user library** of equivalent-length/diameter
//! tables. It lists the
//! built-in and published open tables read-only and the user tables stored in
//! `~/.config/OpenSprink/aequival.json` (editable).
//!
//! The project keeps its own copy ([`spri_model::ProjectTables`]); this module
//! never writes a project except through the explicit `SPRI_AEQUIVAL_USE`
//! action (the same copy rule as `SPRI_TABLES_UPDATE`). Editing a library
//! table therefore leaves every project unchanged.
//!
//! Dialogs are non-blocking: every step is an [`InteractiveCommand`] that
//! dispatches the next `SPRI_AEQUIVAL_*` command; `SPRI_AEQUIVAL_APPLY` mutates
//! the JSON library and reopens the list.
//!
//! German: *Äquivalentlängentabelle*, *Formstück* (fitting), *Armatur*
//! (valve), *Nennweite* (nominal diameter), *Korrekturfaktor*.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogEvent, DialogResponse, DialogValue};
use ocs_plugin_api::host::{CommandStep, HostApi, InteractiveCommand};
use spri_catalog::aequival::{
    export_native_table, AequivalFile, EquivalentLengthTable, TableRow, UserEquivalentTable,
    UserTableError, UserTableLibrary,
};
use spri_model::{Project, TableSource};

use crate::dialog_values::{choice_index, text};
use crate::i18n::{t, tf};
use crate::units;

use super::{Feature, Group, Tool};

/// User-library path relative to `$HOME`.
pub const USER_LIBRARY_RELATIVE: &str = ".config/OpenSprink/aequival.json";

/// Library file name used in the project provenance of a user table.
const USER_LIBRARY_FILE: &str = "aequival.json";

/// The equivalent-length manager (ribbon group **Catalogs (Kataloge)**).
pub static FEATURE: Feature = Feature {
    name: "aequival_manager",
    commands: &[
        "SPRI_AEQUIVAL",
        "SPRI_AEQUIVAL_NEW",
        "SPRI_AEQUIVAL_COPY",
        "SPRI_AEQUIVAL_EDIT",
        "SPRI_AEQUIVAL_DELETE",
        "SPRI_AEQUIVAL_DELETE_APPLY",
        "SPRI_AEQUIVAL_GRID",
        "SPRI_AEQUIVAL_APPLY",
        "SPRI_AEQUIVAL_IMPORT",
        "SPRI_AEQUIVAL_EXPORT",
        "SPRI_AEQUIVAL_COEFF",
        "SPRI_AEQUIVAL_USE",
    ],
    dispatch,
    tools: &[Tool {
        group: Group::Catalogs,
        command: "SPRI_AEQUIVAL",
        label: "ribbon.aequival",
        icon: include_bytes!("../../icons/aequival.svg"),
        large: false,
    }],
};

// ---------------------------------------------------------------------------
// Library entries (built-in + open + user)
// ---------------------------------------------------------------------------

/// Where a listed table comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    /// The built-in default table.
    BuiltIn,
    /// A published open table (`data/equivalent_lengths/*.toml`).
    Open,
    /// A user table in `aequival.json`.
    User,
}

impl EntryKind {
    /// Only user tables can be edited or deleted (S6-03: built-ins and open
    /// tables are copy sources).
    pub fn is_editable(self) -> bool {
        matches!(self, EntryKind::User)
    }

    /// Catalog key of the source label.
    fn label_key(self) -> &'static str {
        match self {
            EntryKind::BuiltIn => "aeq.source_built_in",
            EntryKind::Open => "aeq.source_open",
            EntryKind::User => "aeq.source_user",
        }
    }
}

/// One row of the S6-03 left list.
#[derive(Debug, Clone, PartialEq)]
pub struct LibraryEntry {
    /// Where it comes from.
    pub kind: EntryKind,
    /// Legacy/open/user numeric id (project provenance).
    pub id: i32,
    /// Open-table slug (only for [`EntryKind::Open`]).
    pub slug: String,
    /// Open-table file name (only for [`EntryKind::Open`]).
    pub file: String,
    /// Table title.
    pub name: String,
    /// Filter group / standard.
    pub group: String,
}

impl LibraryEntry {
    /// Command-line key of this entry (`b-2`, `o-<slug>`, `u-1001`).
    pub fn key(&self) -> String {
        match self.kind {
            EntryKind::BuiltIn => format!("b-{}", self.id),
            EntryKind::Open => format!("o-{}", self.slug),
            EntryKind::User => format!("u-{}", self.id),
        }
    }

    /// Source label shown in the list.
    pub fn source_label(&self) -> &'static str {
        t(self.kind.label_key())
    }
}

/// Build the complete list: built-in, open tables, then user tables (S6-03).
pub fn library_entries(user: &UserTableLibrary) -> Vec<LibraryEntry> {
    let mut entries = Vec::new();
    for table in spri_catalog::default_table_file().tables {
        entries.push(LibraryEntry {
            kind: EntryKind::BuiltIn,
            id: table.id,
            slug: String::new(),
            file: "built-in".to_string(),
            name: table.name,
            group: t("aeq.group_built_in").to_string(),
        });
    }
    if let Ok(open) = spri_catalog::open_equivalent_tables() {
        for table in open {
            entries.push(LibraryEntry {
                kind: EntryKind::Open,
                id: table.table.id,
                slug: table.slug,
                file: table.file.to_string(),
                name: table.table.name,
                group: table.source.standard,
            });
        }
    }
    for table in &user.tables {
        entries.push(LibraryEntry {
            kind: EntryKind::User,
            id: table.id,
            slug: String::new(),
            file: USER_LIBRARY_FILE.to_string(),
            name: table.name.clone(),
            group: user_group(table),
        });
    }
    entries
}

/// Group label of a user table; empty groups show as `User`.
fn user_group(table: &UserEquivalentTable) -> String {
    if table.group.trim().is_empty() {
        t("aeq.group_user").to_string()
    } else {
        table.group.trim().to_string()
    }
}

/// Filter options: `All` followed by every distinct group in list order.
pub fn filter_groups(entries: &[LibraryEntry]) -> Vec<String> {
    let mut groups = vec![t("aeq.filter_all").to_string()];
    for entry in entries {
        if !entry.group.trim().is_empty() && !groups.contains(&entry.group) {
            groups.push(entry.group.clone());
        }
    }
    groups
}

/// Entries of one filter (`0` = all).
pub fn filtered_entries(entries: &[LibraryEntry], filter: usize) -> Vec<LibraryEntry> {
    let groups = filter_groups(entries);
    let Some(group) = groups.get(filter).filter(|_| filter > 0) else {
        return entries.to_vec();
    };
    entries
        .iter()
        .filter(|entry| &entry.group == group)
        .cloned()
        .collect()
}

/// Parse a command-line entry key.
pub fn parse_key(key: &str) -> Option<(EntryKind, String)> {
    let (prefix, value) = key.split_once('-')?;
    let kind = match prefix {
        "b" => EntryKind::BuiltIn,
        "o" => EntryKind::Open,
        "u" => EntryKind::User,
        _ => return None,
    };
    if value.is_empty() {
        return None;
    }
    Some((kind, value.to_string()))
}

/// The catalog table behind an entry.
pub fn entry_table(entry: &LibraryEntry, user: &UserTableLibrary) -> Option<EquivalentLengthTable> {
    match entry.kind {
        EntryKind::BuiltIn => spri_catalog::default_table_file()
            .tables
            .into_iter()
            .find(|table| table.id == entry.id),
        EntryKind::Open => spri_catalog::open_equivalent_table(entry.id)
            .ok()
            .map(|open| open.table),
        EntryKind::User => user.get_by_id(entry.id).map(UserEquivalentTable::to_table),
    }
}

/// Project provenance of an entry (the source recorded in the project copy).
pub fn entry_source(entry: &LibraryEntry) -> TableSource {
    match entry.kind {
        EntryKind::BuiltIn => TableSource::BuiltIn { table_id: entry.id },
        EntryKind::Open => TableSource::OpenTable {
            file: entry.file.clone(),
            slug: entry.slug.clone(),
            id: entry.id,
        },
        EntryKind::User => TableSource::Aequival {
            file: USER_LIBRARY_FILE.to_string(),
            table_id: entry.id,
        },
    }
}

/// Version text written into the project provenance.
fn entry_version(entry: &LibraryEntry) -> String {
    match entry.kind {
        EntryKind::BuiltIn => "built-in".to_string(),
        EntryKind::Open => "open table".to_string(),
        EntryKind::User => "user library".to_string(),
    }
}

/// Options of the project dialog's table choice: `Keep current` followed by
/// every library table (built-in, open, user).
pub fn project_table_option_labels() -> Vec<String> {
    project_table_labels(&library_entries(&load_user_library()))
}

/// [`project_table_option_labels`] for an explicit list (testable without a
/// user library on disk).
pub fn project_table_labels(entries: &[LibraryEntry]) -> Vec<String> {
    let mut options = vec![t("aeq.keep_current").to_string()];
    options.extend(
        entries
            .iter()
            .map(|entry| format!("{} — {} ({})", entry.id, entry.name, entry.source_label())),
    );
    options
}

/// Entry key behind a [`project_table_option_labels`] index (`0` = keep).
pub fn project_table_key(index: usize) -> Option<String> {
    index.checked_sub(1).and_then(|index| {
        library_entries(&load_user_library())
            .get(index)
            .map(LibraryEntry::key)
    })
}

/// The project dialog's table choice, held between its steps until the
/// final OK (`setup::command::persist_to_drawing`) adopts it.
fn pending_project_table() -> &'static Mutex<Option<String>> {
    thread_local! {
        // Per thread: the plugin runs on one thread; parallel tests must not share it.
        static PENDING: &'static std::sync::Mutex<Option<String>> =
            Box::leak(Box::new(std::sync::Mutex::new(None)));
    }
    PENDING.with(|cell| *cell)
}

/// Remember the project-dialog choice (`0` = keep the current project table).
pub fn set_pending_project_table(index: usize) {
    let key = project_table_key(index);
    *pending_project_table()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = key;
}

fn take_pending_project_table() -> Option<String> {
    pending_project_table()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .take()
}

/// Forget a choice left by a cancelled project dialog. `SPRI_PROJECT` calls
/// this when it starts a fresh dialog run.
pub(crate) fn clear_pending_project_table() {
    let _ = take_pending_project_table();
}

/// Copy the project-dialog table choice into `project` (not saved here).
///
/// Called only by the project dialog's final save
/// (`setup::command::persist_to_drawing`), so the choice takes effect on OK.
/// Returns the adopted table's name, `Ok(None)` when the dialog kept the
/// current table.
///
/// # Errors
/// The chosen table no longer exists in the library.
pub(crate) fn adopt_pending_project_table(project: &mut Project) -> Result<Option<String>, String> {
    let Some(key) = take_pending_project_table() else {
        return Ok(None);
    };
    let library = load_user_library();
    let Some(entry) = find_entry(&library, &key) else {
        return Err(tf("aeq.table_is_gone", &[("name", &key)]));
    };
    let Some(table) = entry_table(&entry, &library) else {
        return Err(tf("aeq.table_is_gone", &[("name", &entry.name)]));
    };
    let snapshot = spri_catalog::project_tables::from_equivalent_table(
        &table,
        entry_source(&entry),
        entry_version(&entry),
        "SPRI_PROJECT",
    );
    project.tables.set_equivalent_table(snapshot);
    project.sync_derived_inner_diameters();
    Ok(Some(entry.name.clone()))
}

// ---------------------------------------------------------------------------
// Storage
// ---------------------------------------------------------------------------

/// `$HOME/.config/OpenSprink/aequival.json`, or `None` without a home.
pub fn user_library_path() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(|home| library_path_for_home(Path::new(&home)))
}

/// Library path for an explicit home directory (tests avoid the environment).
pub fn library_path_for_home(home: &Path) -> PathBuf {
    home.join(USER_LIBRARY_RELATIVE)
}

/// Read the user library; a missing file is an empty library.
pub fn load_library(path: &Path) -> Result<UserTableLibrary, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => UserTableLibrary::from_json(&text).map_err(|error| error.to_string()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(UserTableLibrary::new()),
        Err(error) => Err(tf(
            "aeq.cannot_read",
            &[("display", &path.display()), ("error", &error)],
        )),
    }
}

/// Write the user library as native JSON, creating parent directories.
pub fn save_library(path: &Path, library: &UserTableLibrary) -> Result<(), String> {
    create_parent(path)?;
    let text = library.to_json().map_err(|error| error.to_string())?;
    std::fs::write(path, text).map_err(|error| {
        tf(
            "aeq.cannot_write",
            &[("display", &path.display()), ("error", &error)],
        )
    })
}

/// Load the library, creating an empty JSON file on first use.
pub fn load_or_create_user_library() -> Result<(PathBuf, UserTableLibrary), String> {
    let path = user_library_path().ok_or_else(|| t("aeq.cannot_locate").to_string())?;
    let existed = path.is_file();
    let library = load_library(&path)?;
    if !existed {
        save_library(&path, &library)?;
    }
    Ok((path, library))
}

/// Best-effort user library for read-only consumers.
pub fn load_user_library() -> UserTableLibrary {
    user_library_path()
        .and_then(|path| load_library(&path).ok())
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
            "aeq.cannot_create",
            &[("display", &parent.display()), ("error", &error)],
        )
    })
}

/// The `SPRI_TABLES` library: the open `AEQUIVAL.dat` (or the built-in table)
/// plus every user table. `update_equivalent_from_library` therefore finds a
/// project table whose source id is a user-table id.
pub(crate) fn library_with_user_tables() -> AequivalFile {
    let mut file =
        crate::persist::load_aequival_library().unwrap_or_else(spri_catalog::default_table_file);
    let user = load_user_library().to_aequival_file();
    for table in user.tables {
        if !file.tables.iter().any(|existing| existing.id == table.id) {
            file.tables.push(table);
        }
    }
    file
}

// ---------------------------------------------------------------------------
// Pending state between the non-blocking dialogs
// ---------------------------------------------------------------------------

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

/// A grid draft waiting for the next `SPRI_AEQUIVAL_GRID` step.
#[derive(Debug, Clone)]
struct GridState {
    draft: UserEquivalentTable,
    error: Option<String>,
}

fn grid_state() -> &'static Mutex<Option<GridState>> {
    thread_local! {
        // Per thread: the plugin runs on one thread; parallel tests must not share it.
        static STATE: &'static std::sync::Mutex<Option<GridState>> =
            Box::leak(Box::new(std::sync::Mutex::new(None)));
    }
    STATE.with(|cell| *cell)
}

fn store_grid(state: GridState) {
    *grid_state()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(state);
}

fn take_grid() -> Option<GridState> {
    grid_state()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .take()
}

/// What `SPRI_AEQUIVAL_APPLY` will do.
#[derive(Debug)]
enum Action {
    Upsert(UserEquivalentTable),
    Import {
        file: String,
        format: usize,
    },
    Export {
        file: String,
        format: usize,
        id: i32,
    },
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

/// Dispatch one `SPRI_AEQUIVAL*` command line.
pub fn dispatch(host: &mut dyn HostApi, cmd: &str) -> bool {
    let mut tokens = cmd.split_whitespace();
    let Some(command) = tokens.next() else {
        return false;
    };
    let argument = tokens.next();
    match command {
        "SPRI_AEQUIVAL" => run_main(host),
        "SPRI_AEQUIVAL_NEW" => run_new(host),
        "SPRI_AEQUIVAL_COPY" => run_copy(host, argument),
        "SPRI_AEQUIVAL_EDIT" => run_edit(host, argument),
        "SPRI_AEQUIVAL_DELETE" => run_delete(host, argument),
        "SPRI_AEQUIVAL_DELETE_APPLY" => apply_delete(host, argument),
        "SPRI_AEQUIVAL_GRID" => run_grid(host),
        "SPRI_AEQUIVAL_APPLY" => apply_pending(host),
        "SPRI_AEQUIVAL_IMPORT" => run_import(host),
        "SPRI_AEQUIVAL_EXPORT" => run_export(host, argument),
        "SPRI_AEQUIVAL_COEFF" => run_coefficients(host),
        "SPRI_AEQUIVAL_USE" => run_use(host, argument),
        _ => return false,
    }
    true
}

fn open_library(host: &mut dyn HostApi) -> Option<(PathBuf, UserTableLibrary)> {
    match load_or_create_user_library() {
        Ok(result) => Some(result),
        Err(error) => {
            host.push_error(&format!("SPRI_AEQUIVAL: {error}"));
            None
        }
    }
}

fn run_main(host: &mut dyn HostApi) {
    let Some((_, library)) = open_library(host) else {
        return;
    };
    let error = take_last_error();
    crate::interactive::start(
        host,
        Box::new(MainCommand {
            library,
            filter: 0,
            error,
            dialog_pending: true,
            pending_action: None,
        }),
    );
}

fn find_entry(library: &UserTableLibrary, key: &str) -> Option<LibraryEntry> {
    let (kind, value) = parse_key(key)?;
    let entries = library_entries(library);
    match kind {
        EntryKind::BuiltIn | EntryKind::User => {
            let id = value.parse::<i32>().ok()?;
            entries
                .into_iter()
                .find(|entry| entry.kind == kind && entry.id == id)
        }
        EntryKind::Open => entries
            .into_iter()
            .find(|entry| entry.kind == kind && entry.slug == value),
    }
}

fn run_new(host: &mut dyn HostApi) {
    if open_library(host).is_none() {
        return;
    }
    let draft = UserEquivalentTable::new(0, t("aeq.new_table"), String::new());
    store_grid(GridState { draft, error: None });
    run_grid(host);
}

fn run_copy(host: &mut dyn HostApi, key: Option<&str>) {
    let Some((_, library)) = open_library(host) else {
        return;
    };
    let Some(entry) = key.and_then(|key| find_entry(&library, key)) else {
        set_last_error(t("aeq.select_a_table_to_copy"));
        run_main(host);
        return;
    };
    let Some(table) = entry_table(&entry, &library) else {
        set_last_error(tf("aeq.table_is_gone", &[("name", &entry.name)]));
        run_main(host);
        return;
    };
    let mut draft = UserEquivalentTable::from_table(&table, 0, String::new());
    draft.name = tf("aeq.copy_name", &[("name", &entry.name)]);
    store_grid(GridState { draft, error: None });
    run_grid(host);
}

fn run_edit(host: &mut dyn HostApi, key: Option<&str>) {
    let Some((_, library)) = open_library(host) else {
        return;
    };
    let Some(entry) = key.and_then(|key| find_entry(&library, key)) else {
        set_last_error(t("aeq.select_a_table_to_edit"));
        run_main(host);
        return;
    };
    if !entry.kind.is_editable() {
        set_last_error(tf("aeq.built_in_read_only", &[("name", &entry.name)]));
        run_main(host);
        return;
    }
    let Some(table) = library.get_by_id(entry.id) else {
        set_last_error(tf("aeq.table_is_gone", &[("name", &entry.name)]));
        run_main(host);
        return;
    };
    store_grid(GridState {
        draft: table.clone(),
        error: None,
    });
    run_grid(host);
}

fn run_delete(host: &mut dyn HostApi, key: Option<&str>) {
    let Some((_, library)) = open_library(host) else {
        return;
    };
    let Some(entry) = key.and_then(|key| find_entry(&library, key)) else {
        set_last_error(t("aeq.select_a_table_to_delete"));
        run_main(host);
        return;
    };
    if !entry.kind.is_editable() {
        set_last_error(tf("aeq.built_in_cannot_delete", &[("name", &entry.name)]));
        run_main(host);
        return;
    }
    let error = take_last_error();
    crate::interactive::start(
        host,
        Box::new(ConfirmDeleteCommand {
            entry,
            error,
            dialog_pending: true,
        }),
    );
}

fn apply_delete(host: &mut dyn HostApi, key: Option<&str>) {
    let Some(key) = key else {
        set_last_error(t("aeq.select_a_table_to_delete"));
        run_main(host);
        return;
    };
    let Some((path, mut library)) = open_library(host) else {
        return;
    };
    let Some((EntryKind::User, value)) = parse_key(key) else {
        host.push_error(&format!("SPRI_AEQUIVAL: {key} is not a user table"));
        run_main(host);
        return;
    };
    let Ok(id) = value.parse::<i32>() else {
        host.push_error(&format!("SPRI_AEQUIVAL: {key} is not a user table id"));
        run_main(host);
        return;
    };
    let Some(removed) = library.remove_by_id(id) else {
        set_last_error(tf("aeq.table_is_gone", &[("name", &key)]));
        run_main(host);
        return;
    };
    match save_library(&path, &library) {
        Ok(()) => host.push_info(&tf(
            "aeq.deleted_table",
            &[
                ("id", &removed.id),
                ("name", &removed.name),
                ("display", &path.display()),
            ],
        )),
        Err(error) => host.push_error(&format!("SPRI_AEQUIVAL: {error}")),
    }
    run_main(host);
}

fn run_grid(host: &mut dyn HostApi) {
    let Some(state) = take_grid() else {
        run_main(host);
        return;
    };
    crate::interactive::start(
        host,
        Box::new(GridCommand {
            state,
            dialog_pending: true,
        }),
    );
}

fn run_import(host: &mut dyn HostApi) {
    let error = take_last_error();
    crate::interactive::start(
        host,
        Box::new(ImportCommand {
            error,
            dialog_pending: true,
        }),
    );
}

fn run_export(host: &mut dyn HostApi, key: Option<&str>) {
    let Some((_, library)) = open_library(host) else {
        return;
    };
    let Some(entry) = key.and_then(|key| find_entry(&library, key)) else {
        set_last_error(t("aeq.select_a_table_to_export"));
        run_main(host);
        return;
    };
    if !entry.kind.is_editable() {
        set_last_error(tf("aeq.only_user_tables_export", &[("name", &entry.name)]));
        run_main(host);
        return;
    }
    let error = take_last_error();
    crate::interactive::start(
        host,
        Box::new(ExportCommand {
            entry,
            error,
            dialog_pending: true,
        }),
    );
}

fn run_coefficients(host: &mut dyn HostApi) {
    crate::interactive::start(
        host,
        Box::new(CoefficientsCommand {
            dialog_pending: true,
        }),
    );
}

fn apply_pending(host: &mut dyn HostApi) {
    let Some(action) = take_action() else {
        set_last_error(t("aeq.no_pending_change"));
        run_main(host);
        return;
    };
    let Some((path, mut library)) = open_library(host) else {
        return;
    };
    let result: Result<String, String> = match action {
        Action::Upsert(mut draft) => {
            if let Err(error) = draft.validate() {
                set_last_error(validation_text(&error));
                store_grid(GridState {
                    draft,
                    error: take_last_error(),
                });
                run_grid(host);
                return;
            }
            if draft.name.trim().is_empty() {
                set_last_error(t("aeq.the_name_must_not_be_empty"));
                store_grid(GridState {
                    draft,
                    error: take_last_error(),
                });
                run_grid(host);
                return;
            }
            let new_id = draft.id == 0;
            if new_id {
                draft.id = library.allocate_id();
            }
            let id = draft.id;
            library.upsert(draft);
            save_library(&path, &library).map(|()| {
                tf(
                    "aeq.saved_table",
                    &[
                        ("id", &id),
                        ("count", &library.tables.len()),
                        ("display", &path.display()),
                    ],
                )
            })
        }
        Action::Import { file, format } => {
            import_file(&mut library, &file, format).and_then(|count| {
                save_library(&path, &library)
                    .map(|()| tf("aeq.imported_tables", &[("count", &count)]))
            })
        }
        Action::Export { file, format, id } => export_file(&library, id, &file, format),
    };
    match result {
        Ok(message) => host.push_info(&message),
        Err(error) => {
            host.push_error(&format!("SPRI_AEQUIVAL: {error}"));
            set_last_error(error);
        }
    }
    run_main(host);
}

fn import_file(library: &mut UserTableLibrary, path: &str, format: usize) -> Result<usize, String> {
    let bytes = std::fs::read(path)
        .map_err(|error| tf("aeq.cannot_read", &[("display", &path), ("error", &error)]))?;
    match format {
        // Native text and native JSON each carry exactly one table.
        0 | 1 => {
            let text = String::from_utf8(bytes)
                .map_err(|error| tf("aeq.not_text", &[("error", &error)]))?;
            let table = if format == 0 {
                UserEquivalentTable::from_native(&text).map_err(|error| validation_text(&error))?
            } else {
                serde_json::from_str::<UserEquivalentTable>(&text)
                    .map_err(|error| tf("aeq.bad_json", &[("error", &error)]))?
            };
            table.validate().map_err(|error| validation_text(&error))?;
            library.add_copy(table);
            Ok(1)
        }
        // An `AEQUIVAL.dat` file: every `[AEQUI_*]` section becomes a table.
        _ => {
            let file = AequivalFile::parse(&bytes).map_err(|error| error.to_string())?;
            let imported = library.import_aequival(&file, t("aeq.group_imported"));
            Ok(imported.len())
        }
    }
}

fn export_file(
    library: &UserTableLibrary,
    id: i32,
    path: &str,
    format: usize,
) -> Result<String, String> {
    let table = library
        .get_by_id(id)
        .ok_or_else(|| tf("aeq.table_is_gone", &[("name", &id)]))?;
    let text = if format == 0 {
        export_native_table(table)
    } else {
        serde_json::to_string_pretty(table).map_err(|error| error.to_string())?
    };
    std::fs::write(path, text)
        .map_err(|error| tf("aeq.cannot_write", &[("display", &path), ("error", &error)]))?;
    Ok(tf(
        "aeq.exported_table",
        &[("id", &table.id), ("name", &table.name), ("display", &path)],
    ))
}

/// Copy a listed table into the active project's own table set.
fn run_use(host: &mut dyn HostApi, key: Option<&str>) {
    let (library_path, library) = match open_library(host) {
        Some(result) => result,
        None => return,
    };
    let Some(entry) = key.and_then(|key| find_entry(&library, key)) else {
        set_last_error(t("aeq.select_a_table_to_use"));
        run_main(host);
        return;
    };
    let Some(table) = entry_table(&entry, &library) else {
        set_last_error(tf("aeq.table_is_gone", &[("name", &entry.name)]));
        run_main(host);
        return;
    };
    let mut project: Project = match crate::persist::load_project(host) {
        Ok(Some(project)) => project,
        Ok(None) => {
            host.push_error(t("aeq.no_project_record"));
            return;
        }
        Err(error) => {
            host.push_error(&format!("SPRI_AEQUIVAL: {error}"));
            return;
        }
    };
    let snapshot = spri_catalog::project_tables::from_equivalent_table(
        &table,
        entry_source(&entry),
        entry_version(&entry),
        "SPRI_AEQUIVAL",
    );
    project.tables.set_equivalent_table(snapshot);
    project.sync_derived_inner_diameters();
    match crate::persist::save_project(host, &project) {
        Ok(()) => host.push_info(&tf(
            "aeq.used_in_project",
            &[("name", &entry.name), ("display", &library_path.display())],
        )),
        Err(error) => host.push_error(&format!("SPRI_AEQUIVAL: cannot save: {error}")),
    }
    run_main(host);
}

// ---------------------------------------------------------------------------
// Dialog definitions
// ---------------------------------------------------------------------------

/// Main list dialog (S6-03 left + right).
pub fn main_dialog(
    entries: &[LibraryEntry],
    groups: &[String],
    filter: usize,
    error: Option<&str>,
) -> DialogDef {
    let mut dialog = DialogDef::new(t("aeq.title")).width(720.0);
    if let Some(error) = error {
        dialog = dialog.with_control(DialogControl::InfoText {
            text: format!("⚠ {error}"),
            align_h: None,
        });
    }
    dialog = dialog.with_control(DialogControl::Choice {
        id: "filter".to_string(),
        label: t("aeq.filter").to_string(),
        options: groups.to_vec(),
        default_index: filter.min(groups.len().saturating_sub(1)),
    });
    dialog = dialog.with_control(DialogControl::Table {
        id: "list".to_string(),
        label: Some(t("aeq.tables").to_string()),
        headers: vec![
            "ID".to_string(),
            t("aeq.name").to_string(),
            t("aeq.standard").to_string(),
            t("aeq.source").to_string(),
        ],
        rows: entries
            .iter()
            .map(|entry| {
                vec![
                    entry.id.to_string(),
                    entry.name.clone(),
                    entry.group.clone(),
                    entry.source_label().to_string(),
                ]
            })
            .collect(),
        allow_add: false,
        allow_delete: false,
    });
    let mut options = vec![t("aeq.select_a_table").to_string()];
    options.extend(
        entries
            .iter()
            .map(|entry| format!("{} — {} ({})", entry.id, entry.name, entry.source_label())),
    );
    dialog = dialog.with_control(DialogControl::Choice {
        id: "table".to_string(),
        label: t("aeq.selected_table").to_string(),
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
            button(0, "aeq.action_new"),
            button(1, "aeq.action_copy"),
            button(2, "aeq.action_edit"),
            button(3, "aeq.action_delete"),
        ]))
        .with_row(ocs_plugin_api::dialog::DialogRow::new(vec![
            button(6, "aeq.action_use"),
            button(4, "aeq.action_import"),
            button(5, "aeq.action_export"),
            button(7, "aeq.action_coefficients"),
        ]))
        .submit_label(t("aeq.close"))
        .cancel_label(t("aeq.close"));
    dialog.with_control(DialogControl::InfoText {
        text: t("aeq.list_help").to_string(),
        align_h: None,
    })
}

/// The ten-column equivalent-length grid (S6-03 right column).
pub fn grid_dialog(draft: &UserEquivalentTable, error: Option<&str>) -> DialogDef {
    let mut dialog = DialogDef::new(t("aeq.grid_title")).width(760.0);
    if let Some(error) = error {
        dialog = dialog.with_control(DialogControl::InfoText {
            text: format!("⚠ {error}"),
            align_h: None,
        });
    }
    dialog = dialog.with_control(DialogControl::Text {
        id: "name".to_string(),
        label: t("aeq.name").to_string(),
        default: draft.name.clone(),
    });
    dialog = dialog.with_control(DialogControl::Text {
        id: "group".to_string(),
        label: t("aeq.group").to_string(),
        default: draft.group.clone(),
    });
    dialog = dialog.with_control(DialogControl::Table {
        id: "rows".to_string(),
        label: Some(t("aeq.grid_label").to_string()),
        headers: grid_headers(),
        rows: draft
            .rows
            .iter()
            .map(|row| {
                vec![
                    row.dn.to_string(),
                    row.inner_diameter_mm.to_string(),
                    row.tee_m.to_string(),
                    row.elbow_welded_m.to_string(),
                    row.elbow_m.to_string(),
                    row.gate_m.to_string(),
                    row.check_m.to_string(),
                    row.wet_alarm_m.to_string(),
                    row.dry_alarm_m.to_string(),
                    row.deluge_m.to_string(),
                ]
            })
            .collect(),
        allow_add: true,
        allow_delete: true,
    });
    dialog.with_control(DialogControl::InfoText {
        text: t("aeq.grid_help").to_string(),
        align_h: None,
    })
}

/// Column headers of the ten-column grid, in S6-03 order.
pub fn grid_headers() -> Vec<String> {
    vec![
        t("aeq.col_dn").to_string(),
        t("aeq.col_diameter_mm").to_string(),
        t("aeq.col_tee_m").to_string(),
        t("aeq.col_elbow_m").to_string(),
        t("aeq.col_elbow_threaded_m").to_string(),
        t("aeq.col_gate_m").to_string(),
        t("aeq.col_check_m").to_string(),
        t("aeq.col_wet_alarm_m").to_string(),
        t("aeq.col_dry_alarm_m").to_string(),
        t("aeq.col_deluge_m").to_string(),
    ]
}

fn delete_dialog(entry: &LibraryEntry, error: Option<&str>) -> DialogDef {
    let mut dialog = DialogDef::new(t("aeq.action_delete")).width(520.0);
    if let Some(error) = error {
        dialog = dialog.with_control(DialogControl::InfoText {
            text: format!("⚠ {error}"),
            align_h: None,
        });
    }
    dialog
        .with_control(DialogControl::InfoText {
            text: tf(
                "aeq.delete_named",
                &[("id", &entry.id), ("name", &entry.name)],
            ),
            align_h: None,
        })
        .submit_label(t("aeq.delete"))
}

fn import_dialog(error: Option<&str>) -> DialogDef {
    let mut dialog = DialogDef::new(t("aeq.action_import")).width(680.0);
    if let Some(error) = error {
        dialog = dialog.with_control(DialogControl::InfoText {
            text: format!("⚠ {error}"),
            align_h: None,
        });
    }
    dialog = dialog.with_control(DialogControl::Choice {
        id: "format".to_string(),
        label: t("aeq.format").to_string(),
        options: vec![
            t("aeq.format_native_text").to_string(),
            t("aeq.format_native_json").to_string(),
            t("aeq.format_aequival_dat").to_string(),
        ],
        default_index: 0,
    });
    dialog = dialog.with_control(DialogControl::FilePicker {
        id: "file".to_string(),
        label: t("aeq.source_file").to_string(),
        default_path: String::new(),
        filter_name: t("aeq.tables").to_string(),
        extensions: vec!["txt".to_string(), "json".to_string(), "dat".to_string()],
        save: false,
    });
    dialog.with_control(DialogControl::InfoText {
        text: t("aeq.import_help").to_string(),
        align_h: None,
    })
}

fn export_dialog(entry: &LibraryEntry, error: Option<&str>) -> DialogDef {
    let mut dialog = DialogDef::new(t("aeq.action_export")).width(680.0);
    if let Some(error) = error {
        dialog = dialog.with_control(DialogControl::InfoText {
            text: format!("⚠ {error}"),
            align_h: None,
        });
    }
    dialog = dialog.with_control(DialogControl::Choice {
        id: "format".to_string(),
        label: t("aeq.format").to_string(),
        options: vec![
            t("aeq.format_native_text").to_string(),
            t("aeq.format_native_json").to_string(),
        ],
        default_index: 0,
    });
    dialog = dialog.with_control(DialogControl::FilePicker {
        id: "file".to_string(),
        label: t("aeq.target_file").to_string(),
        default_path: format!("{}.txt", entry.name),
        filter_name: t("aeq.tables").to_string(),
        extensions: vec!["txt".to_string(), "json".to_string()],
        save: true,
    });
    dialog.with_control(DialogControl::InfoText {
        text: t("aeq.export_help").to_string(),
        align_h: None,
    })
}

/// Read-only C-correction table.
pub fn coefficients_dialog() -> DialogDef {
    // One source for the factor: the calculation's own function
    // (`spri_hydraulics::laws::equivalent_length_c_factor`).
    let rows: Vec<Vec<String>> = (80..=160)
        .step_by(10)
        .map(|c| {
            let factor = spri_hydraulics::laws::equivalent_length_c_factor(c as f64);
            vec![
                c.to_string(),
                format!("{factor:.4}"),
                format!("{} %", (factor * 100.0).round() as i64 - 100),
            ]
        })
        .collect();
    let mut dialog = DialogDef::new(t("aeq.coefficients_title")).width(520.0);
    dialog = dialog.with_control(DialogControl::InfoText {
        text: t("aeq.coefficients_help").to_string(),
        align_h: None,
    });
    dialog.with_control(DialogControl::Table {
        id: "coefficients".to_string(),
        label: Some(t("aeq.coefficients").to_string()),
        headers: vec![
            t("aeq.coefficient_c").to_string(),
            t("aeq.coefficient_factor").to_string(),
            t("aeq.coefficient_change").to_string(),
        ],
        rows,
        allow_add: false,
        allow_delete: false,
    })
}

// ---------------------------------------------------------------------------
// Dialog value parsing
// ---------------------------------------------------------------------------

fn parse_number(text: &str, row: usize, column: &str) -> Result<f64, String> {
    units::parse_number(text)
        .filter(|value| value.is_finite())
        .ok_or_else(|| {
            tf(
                "aeq.not_a_number",
                &[
                    ("row", &row),
                    ("column", &column),
                    ("text", &format!("{text:?}")),
                ],
            )
        })
}

/// Read the grid rows into table rows. Empty rows are ignored; every other
/// row must have all ten cells.
pub fn rows_from_values(values: &HashMap<String, DialogValue>) -> Result<Vec<TableRow>, String> {
    let rows = match values.get("rows") {
        Some(DialogValue::Table(rows)) => rows,
        _ => return Err(t("aeq.the_grid_is_missing").to_string()),
    };
    let headers = grid_headers();
    let mut parsed = Vec::new();
    for (index, cells) in rows.iter().enumerate() {
        let number = index + 1;
        if cells.iter().all(|cell| cell.trim().is_empty()) {
            continue;
        }
        if cells.len() < 10 {
            return Err(tf(
                "aeq.row_needs_ten_values",
                &[("row", &number), ("count", &cells.len())],
            ));
        }
        let dn = parse_number(&cells[0], number, &headers[0])?;
        if (dn - dn.round()).abs() > 1e-9 {
            return Err(tf(
                "aeq.dn_not_integer",
                &[("row", &number), ("value", &cells[0])],
            ));
        }
        let value = |column: usize| parse_number(&cells[column], number, &headers[column]);
        parsed.push(TableRow {
            dn: dn.round() as i32,
            inner_diameter_mm: value(1)?,
            tee_m: value(2)?,
            elbow_welded_m: value(3)?,
            elbow_m: value(4)?,
            gate_m: value(5)?,
            check_m: value(6)?,
            wet_alarm_m: value(7)?,
            dry_alarm_m: value(8)?,
            deluge_m: value(9)?,
        });
    }
    Ok(parsed)
}

/// Apply a submitted grid dialog on top of `fallback`.
///
/// # Errors
/// A message key for a malformed cell or a failed grid validation.
pub fn grid_draft_from_values(
    values: &HashMap<String, DialogValue>,
    fallback: &UserEquivalentTable,
) -> Result<UserEquivalentTable, String> {
    let mut draft = fallback.clone();
    if let Some(name) = text(values, "name") {
        draft.name = name.trim().to_string();
    }
    if let Some(group) = text(values, "group") {
        draft.group = group.trim().to_string();
    }
    draft.rows = rows_from_values(values)?;
    draft.validate().map_err(|error| validation_text(&error))?;
    Ok(draft)
}

/// Human text of a validation failure (i18n keys; the catalog enum stays
/// language neutral).
pub fn validation_text(error: &UserTableError) -> String {
    match error {
        UserTableError::Empty => t("aeq.error_empty").to_string(),
        UserTableError::NonPositiveDn { row, dn } => {
            tf("aeq.error_non_positive_dn", &[("row", row), ("dn", dn)])
        }
        UserTableError::DuplicateDn { row, dn } => {
            tf("aeq.error_duplicate_dn", &[("row", row), ("dn", dn)])
        }
        UserTableError::DnNotAscending { row, dn, previous } => tf(
            "aeq.error_dn_order",
            &[("row", row), ("dn", dn), ("previous", previous)],
        ),
        UserTableError::NonPositiveDiameter { row, value } => tf(
            "aeq.error_non_positive_diameter",
            &[("row", row), ("value", &format!("{value}"))],
        ),
        UserTableError::NegativeLength { row, column, value } => tf(
            "aeq.error_negative_length",
            &[
                ("row", row),
                ("column", &column_label(column)),
                ("value", &format!("{value}")),
            ],
        ),
        UserTableError::Parse { line, message } => {
            tf("aeq.error_parse", &[("line", line), ("message", message)])
        }
        UserTableError::Missing { what } => tf("aeq.error_missing", &[("what", what)]),
    }
}

fn column_label(column: &str) -> &'static str {
    match column {
        "tee" => t("aeq.col_tee_m"),
        "elbow" => t("aeq.col_elbow_m"),
        "threaded elbow" => t("aeq.col_elbow_threaded_m"),
        "gate valve" => t("aeq.col_gate_m"),
        "non-return valve" => t("aeq.col_check_m"),
        "wet alarm valve" => t("aeq.col_wet_alarm_m"),
        "dry alarm valve" => t("aeq.col_dry_alarm_m"),
        "deluge valve" => t("aeq.col_deluge_m"),
        _ => t("aeq.col_diameter_mm"),
    }
}

// ---------------------------------------------------------------------------
// Interactive commands
// ---------------------------------------------------------------------------

struct MainCommand {
    library: UserTableLibrary,
    filter: usize,
    error: Option<String>,
    dialog_pending: bool,
    /// The action button pressed (index into the action list), read by the response.
    pending_action: Option<usize>,
}

impl MainCommand {
    fn current_dialog(&self) -> DialogDef {
        let entries = library_entries(&self.library);
        let groups = filter_groups(&entries);
        let filter = self.filter.min(groups.len().saturating_sub(1));
        let filtered = filtered_entries(&entries, filter);
        main_dialog(&filtered, &groups, filter, self.error.as_deref())
    }
}

impl InteractiveCommand for MainCommand {
    fn prompt(&self) -> String {
        t("aeq.tables").to_string()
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
        Some(self.current_dialog())
    }

    fn on_dialog_action(
        &mut self,
        event: DialogEvent,
    ) -> ocs_plugin_api::dialog::DialogActionResponse {
        if let Some(index) = event
            .control_id
            .strip_prefix("act_")
            .and_then(|index| index.parse::<usize>().ok())
        {
            self.pending_action = Some(index);
            return ocs_plugin_api::dialog::DialogActionResponse::Submit;
        }
        if event.control_id == "filter" {
            if let Some(DialogValue::Choice { index, .. }) = event.value {
                self.filter = index;
                self.error = None;
                return ocs_plugin_api::dialog::DialogActionResponse::ReplaceDialog(Box::new(
                    self.current_dialog(),
                ));
            }
        }
        ocs_plugin_api::dialog::DialogActionResponse::None
    }

    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        self.dialog_pending = false;
        match response {
            DialogResponse::Cancelled => CommandStep::Cancel,
            DialogResponse::Submitted(values) => {
                self.filter = choice_index(&values, "filter").unwrap_or(self.filter);
                let entries = library_entries(&self.library);
                let filtered = filtered_entries(&entries, self.filter);
                let selected = choice_index(&values, "table").unwrap_or(0);
                let entry = selected
                    .checked_sub(1)
                    .and_then(|index| filtered.get(index))
                    .cloned();
                let Some(action) = self
                    .pending_action
                    .take()
                    .or_else(|| choice_index(&values, "action"))
                else {
                    // Close.
                    return CommandStep::Done;
                };
                match action {
                    0 => crate::command_line::dispatch("SPRI_AEQUIVAL_NEW"),
                    4 => crate::command_line::dispatch("SPRI_AEQUIVAL_IMPORT"),
                    7 => crate::command_line::dispatch("SPRI_AEQUIVAL_COEFF"),
                    _ => {
                        let Some(entry) = entry else {
                            set_last_error(t("aeq.select_a_table_first"));
                            return crate::command_line::dispatch("SPRI_AEQUIVAL");
                        };
                        let command = match action {
                            1 => "SPRI_AEQUIVAL_COPY",
                            2 => "SPRI_AEQUIVAL_EDIT",
                            3 => "SPRI_AEQUIVAL_DELETE",
                            5 => "SPRI_AEQUIVAL_EXPORT",
                            _ => "SPRI_AEQUIVAL_USE",
                        };
                        crate::command_line::dispatch(format!("{command} {}", entry.key()))
                    }
                }
            }
        }
    }
}

struct GridCommand {
    state: GridState,
    dialog_pending: bool,
}

impl InteractiveCommand for GridCommand {
    fn prompt(&self) -> String {
        t("aeq.grid_title").to_string()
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
        Some(grid_dialog(&self.state.draft, self.state.error.as_deref()))
    }

    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        self.dialog_pending = false;
        match response {
            DialogResponse::Cancelled => crate::command_line::dispatch("SPRI_AEQUIVAL"),
            DialogResponse::Submitted(values) => {
                match grid_draft_from_values(&values, &self.state.draft) {
                    Ok(draft) => {
                        store_action(Action::Upsert(draft));
                        crate::command_line::dispatch("SPRI_AEQUIVAL_APPLY")
                    }
                    Err(error) => {
                        let draft = self.state.draft.clone();
                        store_grid(GridState {
                            draft,
                            error: Some(error),
                        });
                        crate::command_line::dispatch("SPRI_AEQUIVAL_GRID")
                    }
                }
            }
        }
    }
}

struct ConfirmDeleteCommand {
    entry: LibraryEntry,
    error: Option<String>,
    dialog_pending: bool,
}

impl InteractiveCommand for ConfirmDeleteCommand {
    fn prompt(&self) -> String {
        t("aeq.action_delete").to_string()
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
        Some(delete_dialog(&self.entry, self.error.as_deref()))
    }

    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        self.dialog_pending = false;
        match response {
            DialogResponse::Cancelled => crate::command_line::dispatch("SPRI_AEQUIVAL"),
            DialogResponse::Submitted(_) => crate::command_line::dispatch(format!(
                "SPRI_AEQUIVAL_DELETE_APPLY {}",
                self.entry.key()
            )),
        }
    }
}

struct ImportCommand {
    error: Option<String>,
    dialog_pending: bool,
}

impl InteractiveCommand for ImportCommand {
    fn prompt(&self) -> String {
        t("aeq.action_import").to_string()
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
        Some(import_dialog(self.error.as_deref()))
    }

    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        self.dialog_pending = false;
        match response {
            DialogResponse::Cancelled => crate::command_line::dispatch("SPRI_AEQUIVAL"),
            DialogResponse::Submitted(values) => {
                let path = match values.get("file") {
                    Some(DialogValue::FilePath(path)) if !path.trim().is_empty() => path.clone(),
                    _ => {
                        set_last_error(t("aeq.choose_a_file_first"));
                        return crate::command_line::dispatch("SPRI_AEQUIVAL");
                    }
                };
                let format = choice_index(&values, "format").unwrap_or(0);
                store_action(Action::Import { file: path, format });
                crate::command_line::dispatch("SPRI_AEQUIVAL_APPLY")
            }
        }
    }
}

struct ExportCommand {
    entry: LibraryEntry,
    error: Option<String>,
    dialog_pending: bool,
}

impl InteractiveCommand for ExportCommand {
    fn prompt(&self) -> String {
        t("aeq.action_export").to_string()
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
        Some(export_dialog(&self.entry, self.error.as_deref()))
    }

    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        self.dialog_pending = false;
        match response {
            DialogResponse::Cancelled => crate::command_line::dispatch("SPRI_AEQUIVAL"),
            DialogResponse::Submitted(values) => {
                let path = match values.get("file") {
                    Some(DialogValue::FilePath(path)) if !path.trim().is_empty() => path.clone(),
                    _ => {
                        set_last_error(t("aeq.choose_a_file_first"));
                        return crate::command_line::dispatch("SPRI_AEQUIVAL");
                    }
                };
                let format = choice_index(&values, "format").unwrap_or(0);
                store_action(Action::Export {
                    file: path,
                    format,
                    id: self.entry.id,
                });
                crate::command_line::dispatch("SPRI_AEQUIVAL_APPLY")
            }
        }
    }
}

struct CoefficientsCommand {
    dialog_pending: bool,
}

impl InteractiveCommand for CoefficientsCommand {
    fn prompt(&self) -> String {
        t("aeq.coefficients_title").to_string()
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
        Some(coefficients_dialog())
    }

    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        self.dialog_pending = false;
        match response {
            DialogResponse::Cancelled | DialogResponse::Submitted(_) => {
                crate::command_line::dispatch("SPRI_AEQUIVAL")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_dialog_choice_is_adopted_once_and_a_fresh_run_forgets_it() {
        // Index 1 is the first library entry (a read-only built-in table).
        let key = project_table_key(1).expect("a built-in table");
        set_pending_project_table(1);
        let mut project = Project::new();
        let adopted = adopt_pending_project_table(&mut project).expect("adopt");
        assert!(adopted.is_some(), "the choice takes effect on OK ({key})");
        assert!(project.tables.equivalent_length.is_some());
        // Consumed: a second save adopts nothing.
        assert_eq!(adopt_pending_project_table(&mut project), Ok(None));
        // A cancelled run leaves a choice; the next fresh run clears it.
        set_pending_project_table(1);
        clear_pending_project_table();
        let mut other = Project::new();
        assert_eq!(adopt_pending_project_table(&mut other), Ok(None));
        assert!(other.tables.equivalent_length.is_none());
    }

    fn user_table(id: i32) -> UserEquivalentTable {
        UserEquivalentTable {
            id,
            name: "Example table".to_string(),
            group: "Site".to_string(),
            rows: vec![
                TableRow {
                    dn: 20,
                    inner_diameter_mm: 21.6,
                    tee_m: 1.25,
                    elbow_welded_m: 0.30,
                    elbow_m: 0.63,
                    gate_m: 0.0,
                    check_m: 0.0,
                    wet_alarm_m: 0.0,
                    dry_alarm_m: 0.0,
                    deluge_m: 0.0,
                },
                TableRow {
                    dn: 25,
                    inner_diameter_mm: 27.2,
                    tee_m: 1.54,
                    elbow_welded_m: 0.36,
                    elbow_m: 0.77,
                    gate_m: 0.0,
                    check_m: 0.0,
                    wet_alarm_m: 0.0,
                    dry_alarm_m: 0.0,
                    deluge_m: 0.0,
                },
            ],
        }
    }

    #[test]
    fn user_table_round_trips_through_json_and_native_export() {
        let table = user_table(1001);
        let mut library = UserTableLibrary::new();
        library.upsert(table.clone());
        let json = library.to_json().expect("serialize");
        let back = UserTableLibrary::from_json(&json).expect("parse");
        assert_eq!(back, library);

        let native = export_native_table(&table);
        let imported = UserEquivalentTable::from_native(&native).expect("native import");
        assert_eq!(imported.name, table.name);
        assert_eq!(imported.rows, table.rows);
    }

    fn temporary_directory() -> PathBuf {
        let unique = format!(
            "spri-aequival-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock after the epoch")
                .as_nanos()
        );
        std::env::temp_dir().join(unique)
    }

    #[test]
    fn user_library_round_trips_through_the_storage_file_and_native_export() {
        let directory = temporary_directory();
        let path = directory.join("aequival.json");
        let mut library = UserTableLibrary::new();
        library.upsert(user_table(1001));

        save_library(&path, &library).expect("save library");
        let loaded = load_library(&path).expect("load library");
        assert_eq!(loaded, library);

        // Export one table and import the exported file again.
        let exported = directory.join("table.txt");
        let table = loaded.get_by_id(1001).expect("table");
        std::fs::write(&exported, export_native_table(table)).expect("write export");
        let mut target = UserTableLibrary::new();
        let count = import_file(&mut target, exported.to_str().expect("utf-8 path"), 0)
            .expect("import native table");
        assert_eq!(count, 1);
        let imported = &target.tables[0];
        assert_eq!(imported.name, table.name);
        assert_eq!(imported.rows, table.rows);
        assert_ne!(imported.id, table.id, "import assigns a fresh user id");

        std::fs::remove_dir_all(&directory).expect("clean up");
    }

    #[test]
    fn aequival_section_imports_with_every_column() {
        // Synthetic file written by the test.
        let dat = "[VERSION]\nVersion = 6.00\n\n\
                   [AEQUI_00]\nID = 42\nAnzahl = 2\nGroupNr = 1\n\
                   Name_0 = Synthetic test table\n\
                   D_00 = 20,25\nA_00 = 0,0\nU_00 = 21.6,27.2\n\
                   T_00 = 1.25,1.54\nB_00 = 0.30,0.36\nW_00 = 0.63,0.77\n\
                   S_00 = 0.10,0.20\nK_00 = 0.40,0.50\nN_00 = 0.60,0.70\n\
                   R_00 = 0.80,0.90\nP_00 = 1.10,1.20\n";
        let file = AequivalFile::parse(dat.as_bytes()).expect("parse synthetic DAT");
        let mut library = UserTableLibrary::new();
        let ids = library.import_aequival(&file, "Imported");
        assert_eq!(ids.len(), 1);
        let table = library.get_by_id(ids[0]).expect("imported table");
        let row = &table.rows[0];
        assert_eq!(row.dn, 20);
        assert!((row.inner_diameter_mm - 21.6).abs() < 1e-9);
        assert!((row.tee_m - 1.25).abs() < 1e-9);
        assert!((row.elbow_welded_m - 0.30).abs() < 1e-9);
        assert!((row.elbow_m - 0.63).abs() < 1e-9);
        assert!((row.gate_m - 0.10).abs() < 1e-9);
        assert!((row.check_m - 0.40).abs() < 1e-9);
        assert!((row.wet_alarm_m - 0.60).abs() < 1e-9);
        assert!((row.dry_alarm_m - 0.80).abs() < 1e-9);
        assert!((row.deluge_m - 1.10).abs() < 1e-9);
    }

    #[test]
    fn built_in_and_open_tables_are_read_only() {
        let library = UserTableLibrary::new();
        let entries = library_entries(&library);
        let built_in = entries
            .iter()
            .find(|entry| entry.kind == EntryKind::BuiltIn)
            .expect("built-in table");
        assert!(!built_in.kind.is_editable());
        if let Some(open) = entries.iter().find(|entry| entry.kind == EntryKind::Open) {
            assert!(!open.kind.is_editable());
        }
        assert!(EntryKind::User.is_editable());
    }

    #[test]
    fn grid_validation_rejects_unsorted_duplicate_and_non_positive_values() {
        let mut table = user_table(1001);
        table.rows[1].dn = 15;
        assert!(matches!(
            table.validate(),
            Err(UserTableError::DnNotAscending { .. })
        ));
        table.rows[1].dn = 20;
        assert!(matches!(
            table.validate(),
            Err(UserTableError::DuplicateDn { .. })
        ));
        table.rows[1].dn = 25;
        table.rows[0].dn = 0;
        assert!(matches!(
            table.validate(),
            Err(UserTableError::NonPositiveDn { .. })
        ));
        table.rows[0].dn = 20;
        table.rows[0].inner_diameter_mm = 0.0;
        assert!(matches!(
            table.validate(),
            Err(UserTableError::NonPositiveDiameter { .. })
        ));
        table.rows[0].inner_diameter_mm = 21.6;
        table.rows[0].tee_m = -0.1;
        assert!(matches!(
            table.validate(),
            Err(UserTableError::NegativeLength { .. })
        ));
    }

    #[test]
    fn editing_a_library_table_leaves_the_project_copy_unchanged() {
        let table = user_table(1001);
        let mut library = UserTableLibrary::new();
        library.upsert(table.clone());
        let mut project = Project::new();
        let snapshot = spri_catalog::project_tables::from_equivalent_table(
            &table.to_table(),
            TableSource::Aequival {
                file: USER_LIBRARY_FILE.to_string(),
                table_id: table.id,
            },
            "user library",
            "test",
        );
        project.tables.set_equivalent_table(snapshot);
        let before = project
            .tables
            .equivalent_length
            .clone()
            .expect("project table");
        let hash_before = project.tables.content_hash();

        // Edit the library: the project copy is a value copy, not a reference.
        let mut edited = table;
        edited.rows[0].tee_m = 9.99;
        library.upsert(edited);
        assert_eq!(
            project
                .tables
                .equivalent_length
                .as_ref()
                .expect("project table"),
            &before
        );
        assert_eq!(
            project.tables.content_hash(),
            hash_before,
            "the calculation reads only the project copy"
        );
        assert!((before.rows[0].tee_m - 1.25).abs() < 1e-12);

        // Only the explicit update adopts the library value.
        let file = library.to_aequival_file();
        let changed =
            spri_catalog::project_tables::update_equivalent_from_library(&mut project, &file)
                .expect("update finds the user table by id");
        assert!(changed > 0);
        assert!(
            (project
                .tables
                .equivalent_length
                .as_ref()
                .expect("updated")
                .rows[0]
                .tee_m
                - 9.99)
                .abs()
                < 1e-12
        );
    }

    #[test]
    fn project_dialog_table_list_includes_user_tables() {
        let mut library = UserTableLibrary::new();
        library.upsert(user_table(1001));
        let labels = project_table_labels(&library_entries(&library));
        assert_eq!(labels[0], "Keep the current project table");
        assert!(
            labels.iter().any(|label| label.contains("Example table")),
            "{labels:?}"
        );
    }

    #[test]
    fn main_dialog_lists_filter_the_table_choice_and_action_buttons() {
        let library = UserTableLibrary::new();
        let entries = library_entries(&library);
        let groups = filter_groups(&entries);
        let dialog = main_dialog(&entries, &groups, 0, None);
        let ids: Vec<&str> = dialog
            .rows
            .iter()
            .flat_map(|row| row.controls.iter())
            .filter_map(|control| control.id())
            .collect();
        assert_eq!(
            ids,
            [
                "filter", "list", "table", "act_0", "act_1", "act_2", "act_3", "act_6", "act_4",
                "act_5", "act_7"
            ]
        );
        let table = dialog
            .rows
            .iter()
            .flat_map(|row| row.controls.iter())
            .find_map(|control| match control {
                DialogControl::Table { headers, .. } => Some(headers.clone()),
                _ => None,
            })
            .expect("list table");
        assert_eq!(table.len(), 4);
    }

    #[test]
    fn grid_has_the_ten_columns_of_s6_03() {
        let headers = grid_headers();
        assert_eq!(headers.len(), 10);
        assert_eq!(headers[0], "DN");
        assert!(headers[1].contains("mm"));
        for header in &headers[2..] {
            assert!(header.contains('m'), "{header}");
        }
    }

    #[test]
    fn coefficients_come_from_the_calculation_function() {
        let dialog = coefficients_dialog();
        let rows = dialog
            .rows
            .iter()
            .flat_map(|row| row.controls.iter())
            .find_map(|control| match control {
                DialogControl::Table { rows, .. } => Some(rows.clone()),
                _ => None,
            })
            .expect("coefficient table");
        let c120 = rows.iter().find(|row| row[0] == "120").expect("C 120 row");
        assert_eq!(c120[1], "1.0000");
        let c140 = rows.iter().find(|row| row[0] == "140").expect("C 140 row");
        let expected = spri_hydraulics::laws::equivalent_length_c_factor(140.0);
        assert_eq!(c140[1], format!("{expected:.4}"));
    }

    #[test]
    fn an_action_button_submits_and_dispatches_its_command() {
        let mut command = MainCommand {
            library: UserTableLibrary::new(),
            filter: 0,
            error: None,
            dialog_pending: true,
            pending_action: None,
        };
        let response = command.on_dialog_action(DialogEvent {
            control_id: "act_0".to_string(),
            action: "click".to_string(),
            value: None,
            current_values: Default::default(),
        });
        assert_eq!(
            response,
            ocs_plugin_api::dialog::DialogActionResponse::Submit
        );
        match command.on_dialog_response(DialogResponse::Submitted(Default::default())) {
            CommandStep::Dispatch(line) => assert_eq!(line, "SPRI_AEQUIVAL_NEW"),
            other => panic!("{other:?}"),
        }
        // Close without a button ends the command.
        command.dialog_pending = true;
        assert!(matches!(
            command.on_dialog_response(DialogResponse::Submitted(Default::default())),
            CommandStep::Done
        ));
    }
}
