//! `spri-ocs` — Open CAD Studio plugin for sprinkler hydraulics
//! (Sprinklerberechnung).
//!
//! Layer B plugin on top of the workspace's Layer C engine
//! (`spri-hydraulics`), following the OCS plugin template.
//! It only uses the stable contract crate `ocs_plugin_api`; no OCS internals
//! are referenced and nothing is vendored.
//!
//! # Surface
//! * Ribbon tab **Sprinkler** (`CadModule`) with three icon groups:
//!   **Project** (`SPRI_PROJECT`, `SPRI_SETUP`),
//!   **Draw** (`SPRI_PIPE`, `SPRI_SPRINKLER`, `SPRI_CONVERT`, `SPRI_SUPPLY`,
//!   `SPRI_VALVE`, `SPRI_DESIGNAREA`) and
//!   **Calculate** (`SPRI_CHECK`, `SPRI_CALC`, `SPRI_DELIVERY`, `SPRI_RESULTS`, `SPRI_LABELS`).
//!   Every tool uses an embedded SVG from `crates/spri-ocs/icons/`.
//! * Settings dialogs are owned by the interactive command
//!   (`InteractiveCommand::modal_dialog` / `on_dialog_response`): OCS's
//!   `HostApi::show_dialog` is non-blocking and always returns `Cancelled`.
//! * The engine version is shown in `SPRI_OPTIONS` and in the results
//!   window (there is no separate "About" command).
//!
//! This crate is the plugin skeleton; drawing import/export and the full
//! design workflow build on it.

#![forbid(unsafe_code)]
// The OCS `export_plugin!` macro emits `ocs_plugin_run(socket: *const c_char)`.
// Clippy flags that generated C-ABI wrapper; the macro cannot carry an
// attribute and `OpenCADStudio/` is read-only, so scope the allow to this crate.
#![allow(clippy::not_unsafe_ptr_arg_deref)]

pub mod calc;
pub mod command_line;
pub(crate) mod dialog_values;
pub mod draw;
pub mod drawing_units;
pub mod features;
pub mod i18n;
pub mod interactive;
pub mod panel;
pub mod persist;
pub(crate) mod profile;
pub mod setup;
pub(crate) mod undo;
pub mod units;

use crate::i18n::{t, tf};
use ocs_plugin_api::export_plugin;
use ocs_plugin_api::host::{BuiltinPlugin, HostApi};
use ocs_plugin_api::manifest::{ApiVersion, PluginManifest};
use ocs_plugin_api::ribbon::{CadModule, IconKind, ModuleEvent, RibbonGroup, RibbonItem, ToolDef};

/// Version of the hydraulic engine linked into this plugin.
///
/// Every workspace crate shares `[workspace.package] version`, so this is the
/// `spri-hydraulics` version as well. Cargo does not expose a dependency's
/// package version to its dependents, hence the one constant.
pub const ENGINE_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Plugin id, also recorded in `plugin.toml` (the pre-load discovery file).
pub const PLUGIN_ID: &str = "spri-ocs";

static MANIFEST: PluginManifest = PluginManifest {
    id: PLUGIN_ID,
    name: "Sprinkler (Open Sprink)",
    version: env!("CARGO_PKG_VERSION"),
    description: "Sprinkler hydraulic design and calculation (Sprinklerberechnung).",
    api_version: ApiVersion::CURRENT,
    ribbon_order: 60,
    xdata_apps: &[],
    command_prefixes: &["SPRI_"],
};

/// The plugin entry point (`BuiltinPlugin`).
pub struct SpriPlugin;

impl SpriPlugin {
    /// Construct the plugin. Used by `export_plugin!` and by the tests.
    pub fn new() -> Self {
        SpriPlugin
    }
}

impl Default for SpriPlugin {
    fn default() -> Self {
        Self::new()
    }
}

impl BuiltinPlugin for SpriPlugin {
    fn manifest(&self) -> &'static PluginManifest {
        &MANIFEST
    }

    fn ribbon(&self) -> Box<dyn CadModule> {
        crate::i18n::init_once();
        Box::new(SprinklerModule)
    }

    /// Declare the Properties-panel classes as soon as the plugin connects.
    fn on_load(&mut self, host: &mut dyn HostApi) {
        crate::i18n::init_once();
        crate::persist::register_plugin_classes(host);
    }

    fn on_notification(
        &mut self,
        _command_id: Option<u64>,
        notification: ocs_plugin_api::host::HostNotification,
    ) {
        if matches!(
            notification,
            ocs_plugin_api::host::HostNotification::DocumentOpened { .. }
        ) {
            crate::persist::note_document_opened();
        }
    }

    fn dispatch(&self, host: &mut dyn HostApi, cmd: &str) -> bool {
        // Internal lines arrive as one `VERB:payload` token (`command_line`).
        let decoded = crate::command_line::decode(cmd);
        let cmd = decoded.as_str();
        // Class declarations are session/tab state; re-declare before
        // any command so a drawing opened in a new tab gets the Properties
        // panel section. Registration is idempotent.
        let mut profile = crate::profile::Profile::start(cmd);
        crate::persist::register_plugin_classes(host);
        profile.mark("register_classes");
        crate::calc::poll_notifications(host);
        profile.mark("poll_notifications");
        // The safety notice, once per session: not approved, verify every result.
        static SAFETY_NOTICE: std::sync::Once = std::sync::Once::new();
        SAFETY_NOTICE.call_once(|| host.push_info(crate::i18n::t("plugin.safety_notice")));
        // The maintenance passes below may write many stamps and records (the
        // first command after opening an older drawing rewrites hundreds). Outside
        // a group every write is a host history step holding two full copies of
        // the drawing: on a 95k-entity plan that exhausted memory and froze the PC
        // (17 Nov). One group makes them one step — the whole command is one
        // group: maintenance, the command, the stale-results flag and the pipe
        // labels. Grouped separately, one element edit was four undo steps and
        // one Ctrl+Z reverted the labels only, a second the stale flag while the
        // edit stayed. Interactive commands only start
        // here; their later edits make their own steps.
        let command_label = crate::command_line::decode(cmd)
            .split_whitespace()
            .next()
            .unwrap_or("Open Sprink")
            .to_string();
        crate::undo::begin(host, &command_label);
        crate::persist::remark_display_after_open(host);
        profile.mark("remark_display");
        crate::calc::cleanup_after_drawing_change(host);
        profile.mark("cleanup_after_change");
        // The drawing's project record is the truth: load its header/settings
        // into the session before every command, otherwise a fresh session
        // shows default dialog values (e.g. the calculation mode reset).
        crate::setup::sync_session_from_drawing(host);
        profile.mark("sync_session");
        // Elements copied with OCS Copy/Array carry the source element's id; give them their own
        // before any command reads the network or the design areas.
        if let Ok(count) = crate::persist::repair_duplicate_ids(host) {
            if count > 0 {
                host.push_info(&tf("persist.copies_renumbered", &[("count", &count)]));
            }
        }
        profile.mark("repair_ids");
        let command = cmd.split_whitespace().next().unwrap_or("");
        if matches!(
            command,
            "SPRI_SETUP" | "SPRI_PANEL" | "SPRI_EDIT" | "SPRI_PROJECT_APPLY"
        ) {
            if let Err(error) = crate::persist::ensure_element_records(host) {
                host.push_info(&tf(
                    "persist.cannot_back_fill_element_properties",
                    &[("error", &error)],
                ));
            }
        }
        profile.mark("ensure_records");
        let handled = match cmd.split_whitespace().next() {
            Some("SPRI_PROJECT") => {
                setup::run_project_command(host);
                true
            }
            Some("SPRI_PROJECT_APPLY") => {
                setup::apply_project_command(host);
                features::design_area::refresh_display(host);
                calc::refresh_panel_from_record(host);
                if setup::take_open_protection() {
                    features::protection::open(host);
                }
                true
            }
            Some("SPRI_SETUP") => {
                setup::run_setup_command(host);
                true
            }
            Some("SPRI_PANEL") => {
                calc::refresh_panel_from_record(host);
                true
            }
            Some(_) => {
                let handled = features::dispatch(host, cmd)
                    || draw::dispatch(host, cmd)
                    || calc::dispatch(host, cmd);
                // Dialog-driven commands finish through an `_APPLY` command: refresh the panel then.
                if handled && cmd.contains("_APPLY") && !cmd.starts_with("SPRI_CALC") {
                    calc::refresh_panel_from_record(host);
                }
                handled
            }
            None => false,
        };
        profile.mark("command");
        // Drafting pipe labels are redrawn after every change; they belong to the pipe.
        if handled && command != "SPRI_PIPE_LABELS" {
            features::pipe_labels::refresh(host);
        }
        crate::undo::end(host);
        profile.mark("pipe_labels");
        profile.finish();
        handled
    }
}

/// Ribbon tab **Sprinkler** (Sprinkler).
struct SprinklerModule;

impl CadModule for SprinklerModule {
    fn id(&self) -> &'static str {
        PLUGIN_ID
    }

    fn title(&self) -> &'static str {
        "Sprinkler"
    }

    fn ribbon_groups(&self) -> &[RibbonGroup] {
        static GROUPS: std::sync::OnceLock<Vec<RibbonGroup>> = std::sync::OnceLock::new();
        GROUPS.get_or_init(|| {
            let mut groups = vec![RibbonGroup {
                title: t("ribbon.group.project"),
                tools: vec![
                    RibbonItem::LargeTool(ToolDef {
                        id: "SPRI_PROJECT",
                        label: t("ribbon.project"),
                        icon: IconKind::Svg(include_bytes!("../icons/project.svg")),
                        event: ModuleEvent::Command("SPRI_PROJECT".to_string()),
                    }),
                    RibbonItem::LabeledTool(ToolDef {
                        id: "SPRI_SETUP",
                        label: t("ribbon.setup"),
                        icon: IconKind::Svg(include_bytes!("../icons/setup.svg")),
                        event: ModuleEvent::Command("SPRI_SETUP".to_string()),
                    }),
                    RibbonItem::LabeledTool(ToolDef {
                        id: "SPRI_PANEL",
                        label: t("ribbon.panel"),
                        icon: IconKind::Svg(include_bytes!("../icons/panel.svg")),
                        event: ModuleEvent::Command("SPRI_PANEL".to_string()),
                    }),
                ],
            }];
            // Calculate sits before Draw: the ribbon collapses panels from the right when the
            // window is too narrow, and the calculation tools must stay on the panel; the
            // long Draw panel shrinks to icons first.
            groups.extend(calc::ribbon_group());
            groups.extend(draw::ribbon_group());
            // Registered features add their tools to the matching group, or
            // to a new group after the built-in ones.
            for group in features::Group::ORDER {
                let tools = features::tools_for(group);
                if tools.is_empty() {
                    continue;
                }
                match groups.iter_mut().find(|g| g.title == group.title()) {
                    Some(existing) => existing.tools.extend(tools),
                    None => groups.push(RibbonGroup {
                        title: group.title(),
                        tools,
                    }),
                }
            }
            for group in &mut groups {
                sort_tools(group);
            }
            groups
        })
    }
}

/// Ribbon order per group: drawing tools by element, then editing, then display;
/// calculation first, then its results,
/// then the area searches and the numbering tools. Tools not listed keep their order at the end.
const TOOL_ORDER: &[&str] = &[
    // Project
    "SPRI_PROJECT",
    "SPRI_SETUP",
    "SPRI_PANEL",
    "SPRI_OPTIONS",
    "SPRI_FLOORS",
    "SPRI_PROTECTION",
    "SPRI_FOAM",
    "SPRI_IMPORT_EXPORT",
    // Draw: pipes
    "SPRI_PIPE",
    "SPRI_SPRINKLER",
    "SPRI_BRANCH",
    "SPRI_DISTRIBUTION",
    "SPRI_MAIN",
    "SPRI_RISER",
    "SPRI_SPRINKLER_DROP",
    "SPRI_PIPE_UNDO",
    // Draw: equipment
    "SPRI_SUPPLY",
    "SPRI_PUMP",
    "SPRI_VALVE",
    "SPRI_HYDRANT",
    // Draw: areas
    "SPRI_DESIGNAREA",
    "SPRI_LAYOUT",
    // Draw: edit
    "SPRI_EDIT",
    "SPRI_CONVERT",
    "SPRI_BLOCKS_TO_SPRINKLERS",
    // Draw: display
    "SPRI_PIPE_LABELS",
    "SPRI_SYMBOLS_TOGGLE",
    "SPRI_FITTINGS_3D",
    "SPRI_VIEW",
    "SPRI_VIEW_ISO_LEFT",
    "SPRI_VIEW_ISO_RIGHT",
    // Calculate
    "SPRI_CALC",
    "SPRI_DELIVERY",
    "SPRI_CHECK",
    "SPRI_RESULTS",
    "SPRI_CLEAR_RESULTS",
    "SPRI_REPORT",
    "SPRI_STATUS",
    "SPRI_LABELS_SETUP",
    "SPRI_COLOR",
    "SPRI_CALC_ALL",
    "SPRI_AREA_SEARCH",
    "SPRI_SCHLUESSEL",
    "SPRI_FIND",
    "SPRI_RENUMBER",
    "SPRI_COMPACT",
    "SPRI_PIPE_VOLUME",
];

fn tool_id(item: &RibbonItem) -> Option<&'static str> {
    match item {
        RibbonItem::LargeTool(tool) | RibbonItem::LabeledTool(tool) | RibbonItem::Tool(tool) => {
            Some(tool.id)
        }
        _ => None,
    }
}

/// Sort a group's tools by [`TOOL_ORDER`]; large tools stay in front of the small ones.
fn sort_tools(group: &mut RibbonGroup) {
    let rank = |item: &RibbonItem| {
        let large = matches!(item, RibbonItem::LargeTool(_));
        let position = tool_id(item)
            .and_then(|id| TOOL_ORDER.iter().position(|known| *known == id))
            .unwrap_or(TOOL_ORDER.len());
        (!large, position)
    };
    group.tools.sort_by_key(rank);
}

// `export_plugin!` emits the C entry point `ocs_plugin_run(socket: *const c_char)`
// declared by the OCS contract; the dereference happens inside the macro before
// the safe Rust runner is called. The lint is about that generated C ABI
// wrapper, not this crate's code.
export_plugin!(SpriPlugin);

#[cfg(test)]
mod tests {
    use super::*;
    use ocs_plugin_api::host::{
        Document, DocumentReader, EntityType, ExtendedDataRecord, Handle, InteractiveCommand,
        ReaderEntity, XRecordEntry,
    };

    /// A minimal in-process host for the plugin API: enough surface to run
    /// `dispatch` and capture the command-line output, no CAD behavior.
    /// Equivalent to `NullHost` from `ocs_plugin_api::process`.
    struct MockHost {
        doc: Document,
        info: Vec<String>,
        errors: Vec<String>,
        interactive: Option<Box<dyn InteractiveCommand>>,
        /// How often the (broken) `HostApi::show_dialog` was called.
        dialog_calls: usize,
        /// Named-object XRecords (`path/name`), enough for `save_project`.
        xrecords: std::collections::HashMap<(String, String), Vec<XRecordEntry>>,
    }

    impl Default for MockHost {
        fn default() -> Self {
            Self {
                doc: Document::new(),
                info: Vec::new(),
                errors: Vec::new(),
                interactive: None,
                dialog_calls: 0,
                xrecords: std::collections::HashMap::new(),
            }
        }
    }

    impl HostApi for MockHost {
        fn tab_index(&self) -> usize {
            0
        }

        fn document(&self) -> &Document {
            &self.doc
        }

        fn document_mut(&mut self) -> &mut Document {
            &mut self.doc
        }

        fn add_entity(&mut self, _entity: EntityType) -> Handle {
            Handle::default()
        }

        fn bump_geometry(&mut self) {}

        fn read_record(&self, _handle: Handle, _app_name: &str) -> Option<&ExtendedDataRecord> {
            None
        }

        fn write_record(&mut self, _handle: Handle, _record: ExtendedDataRecord) -> bool {
            false
        }

        fn remove_record(&mut self, _handle: Handle, _app_name: &str) -> bool {
            false
        }

        fn push_undo(&mut self, _label: &str) {}

        fn set_dirty(&mut self) {}

        fn push_info(&mut self, msg: &str) {
            self.info.push(msg.to_string());
        }

        fn push_output(&mut self, _msg: &str) {}

        fn push_error(&mut self, msg: &str) {
            self.errors.push(msg.to_string());
        }

        fn start_interactive(&mut self, command: Box<dyn InteractiveCommand>) {
            self.interactive = Some(command);
        }

        fn show_dialog(
            &mut self,
            _dialog: ocs_plugin_api::dialog::DialogDef,
        ) -> ocs_plugin_api::dialog::DialogResponse {
            // Match the real OCS host: return Cancelled immediately.
            self.dialog_calls += 1;
            ocs_plugin_api::dialog::DialogResponse::Cancelled
        }

        fn plugin_state_any(&self, _plugin_id: &str) -> Option<&(dyn std::any::Any + Send + Sync)> {
            None
        }

        fn plugin_state_any_mut(
            &mut self,
            _plugin_id: &str,
        ) -> Option<&mut (dyn std::any::Any + Send + Sync)> {
            None
        }

        fn ensure_plugin_state_any(
            &mut self,
            _plugin_id: &'static str,
            _init: &mut dyn FnMut() -> Box<dyn std::any::Any + Send + Sync>,
        ) -> Option<&mut (dyn std::any::Any + Send + Sync)> {
            None
        }

        fn document_reader(&self) -> Box<dyn DocumentReader + '_> {
            Box::new(EmptyReader)
        }

        fn create_xrecord(
            &mut self,
            dictionary_path: &[&str],
            name: &str,
            entries: Vec<XRecordEntry>,
        ) -> Result<Handle, String> {
            let key = (dictionary_path.join("/"), name.to_string());
            if self.xrecords.contains_key(&key) {
                return Err("record exists".to_string());
            }
            self.xrecords.insert(key, entries);
            Ok(Handle::new(1))
        }

        fn read_xrecord(
            &self,
            dictionary_path: &[&str],
            name: &str,
        ) -> Result<Vec<XRecordEntry>, String> {
            self.xrecords
                .get(&(dictionary_path.join("/"), name.to_string()))
                .cloned()
                .ok_or_else(|| "record missing".to_string())
        }

        fn update_xrecord(
            &mut self,
            dictionary_path: &[&str],
            name: &str,
            entries: Vec<XRecordEntry>,
        ) -> Result<Handle, String> {
            match self
                .xrecords
                .get_mut(&(dictionary_path.join("/"), name.to_string()))
            {
                Some(slot) => {
                    *slot = entries;
                    Ok(Handle::new(1))
                }
                None => Err("record missing".to_string()),
            }
        }
    }

    struct EmptyReader;

    impl DocumentReader for EmptyReader {
        fn entity_count(&self) -> usize {
            0
        }

        fn for_each_entity(&self, _f: &mut dyn FnMut(ReaderEntity<'_>)) {}

        fn layer_name(&self, _handle: Handle) -> Option<&str> {
            None
        }

        fn app_id_name(&self, _handle: Handle) -> Option<&str> {
            None
        }
    }

    #[test]
    fn manifest_mirrors_plugin_toml() {
        let manifest = SpriPlugin::new().manifest();
        assert_eq!(manifest.id, "spri-ocs");
        assert_eq!(manifest.name, "Sprinkler (Open Sprink)");
        assert_eq!(manifest.api_version.major, 66);
        assert_eq!(manifest.command_prefixes, &["SPRI_"]);
        // The host's pre-load gate must accept this API major.
        assert!(ocs_plugin_api::host_accepts_plugin_version(
            manifest.api_version.major
        ));
        // Guard against `plugin.toml` and the compiled manifest drifting apart.
        let manifest_file = include_str!("../plugin.toml");
        assert!(manifest_file.contains("id = \"spri-ocs\""));
        assert!(manifest_file.contains("name = \"Sprinkler (Open Sprink)\""));
        assert!(manifest_file.contains("api_version = 66"));
        // Guard against a silent ABI bump: built against v2026.51 (API v66).
        assert_eq!(ApiVersion::CURRENT.major, 66);
    }

    #[test]
    fn ribbon_exposes_project_draw_calculate_groups_with_svg_icons() {
        let module = SpriPlugin::new().ribbon();
        assert_eq!(module.title(), "Sprinkler");
        let groups = module.ribbon_groups();
        // The built-in groups come first; feature-only groups follow in
        // `features::Group::ORDER` (today: the pump catalog's "Catalogs").
        let titles: Vec<&str> = groups.iter().map(|g| g.title).collect();
        assert_eq!(titles, ["Project", "Calculate", "Draw", "Catalogs"]);

        let mut all_ids = Vec::new();
        let mut icons = 0usize;
        for group in groups {
            for item in &group.tools {
                let tool = match item {
                    RibbonItem::LargeTool(tool)
                    | RibbonItem::LabeledTool(tool)
                    | RibbonItem::Tool(tool) => tool,
                    _ => panic!("unexpected ribbon item"),
                };
                all_ids.push(tool.id);
                if matches!(tool.icon, IconKind::Svg(_)) {
                    icons += 1;
                }
            }
        }
        for expected in [
            "SPRI_PROJECT",
            "SPRI_SETUP",
            "SPRI_PIPE",
            "SPRI_CONVERT",
            "SPRI_BRANCH",
            "SPRI_SPRINKLER",
            "SPRI_SUPPLY",
            "SPRI_VALVE",
            "SPRI_DESIGNAREA",
            "SPRI_CHECK",
            "SPRI_CALC",
            "SPRI_RESULTS",
            "SPRI_IMPORT_EXPORT",
        ] {
            assert!(all_ids.contains(&expected), "missing {expected}");
        }
        assert_eq!(icons, all_ids.len(), "every tool must use an SVG icon");
        for gone in [
            "SPRI_PIPE_UNDO",
            "SPRI_PIPE_LABELS",
            "SPRI_PROTECTION",
            "SPRI_CONNECT_CROSSINGS",
        ] {
            assert!(!all_ids.contains(&gone), "{gone} has no ribbon button");
        }
        // Draw: the two large tools and 15 small ones fill the panel without gaps.
        let draw = groups
            .iter()
            .find(|g| g.title == "Draw")
            .expect("draw group");
        let small = draw
            .tools
            .iter()
            .filter(|item| !matches!(item, RibbonItem::LargeTool(_)))
            .count();
        assert_eq!((draw.tools.len() - small, small), (2, 15));

        match &groups[0].tools[0] {
            RibbonItem::LargeTool(tool) => {
                assert_eq!(tool.id, "SPRI_PROJECT");
                match &tool.event {
                    ModuleEvent::Command(command) => assert_eq!(command, "SPRI_PROJECT"),
                    _ => panic!("expected ModuleEvent::Command"),
                }
            }
            _ => panic!("expected a large project tool"),
        }
    }

    #[test]
    fn project_data_is_one_window_with_pages_applied_at_once() {
        use ocs_plugin_api::dialog::{DialogActionResponse, DialogEvent, DialogResponse};
        use ocs_plugin_api::host::CommandStep;

        let plugin = SpriPlugin::new();
        let mut host = MockHost::default();
        assert!(plugin.dispatch(&mut host, "SPRI_PROJECT"));
        assert_eq!(host.dialog_calls, 0, "show_dialog must never be used");
        let mut window = host
            .interactive
            .take()
            .expect("SPRI_PROJECT must start an interactive command");
        let dialog = window.modal_dialog().expect("dialog");
        assert_eq!(dialog.title, "Project data");
        assert_eq!(dialog.submit_label, "Apply");
        let text = format!("{dialog:?}");
        for page in ["page_extras", "page_cover", "page_basis"] {
            assert!(text.contains(page), "page button {page}: {text}");
        }

        // Switch to the design basis page, keeping the general page's values.
        let values = setup::default_values(&dialog);
        let response = window.on_dialog_action(DialogEvent {
            control_id: "page_basis".to_string(),
            action: "click".to_string(),
            value: None,
            current_values: values,
        });
        let DialogActionResponse::ReplaceDialog(basis) = response else {
            panic!("the page switch rebuilds the dialog");
        };
        assert!(format!("{basis:?}").contains("design_density_mm_min"));

        // Apply from the basis page validates everything and reports.
        let mut values = setup::default_values(&basis);
        values.insert(
            "design_density_mm_min".to_string(),
            ocs_plugin_api::dialog::DialogValue::Number(5.0),
        );
        values.insert(
            "design_area_m2".to_string(),
            ocs_plugin_api::dialog::DialogValue::Number(72.0),
        );
        match window.on_dialog_response(DialogResponse::Submitted(values)) {
            CommandStep::Dispatch(script) => assert_eq!(script, "SPRI_PROJECT_APPLY"),
            other => panic!("expected Dispatch, got {other:?}"),
        }
        assert!(window.modal_dialog().is_none(), "the window closes");
        assert!(plugin.dispatch(&mut host, "SPRI_PROJECT_APPLY"));
        assert!(host.errors.is_empty(), "errors: {:?}", host.errors);
        assert!(host
            .info
            .iter()
            .any(|message| message.contains("SPRI_PROJECT: VdS CEA 4001")));
    }

    #[test]
    fn unknown_commands_are_not_consumed() {
        let plugin = SpriPlugin::new();
        let mut host = MockHost::default();

        assert!(!plugin.dispatch(&mut host, "LINE"));
        assert!(!plugin.dispatch(&mut host, "SPRI_UNKNOWN"));
        assert!(host.info.is_empty());
        assert!(host.errors.is_empty());
    }
}
