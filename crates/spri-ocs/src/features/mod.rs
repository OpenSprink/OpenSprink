//! Feature registry: the one place new plugin features plug in.
//!
//! A feature is a self-contained module under `src/features/` that owns its
//! commands, dialogs, ribbon tools and tests. Adding a feature touches only
//! its own files plus **one line** in [`FEATURES`] (and one `mod` line
//! below), so several features can be developed in parallel without editing
//! `lib.rs`, `draw/` or `calc/`.
//!
//! Dispatch order (`lib.rs`): the fixed project commands, then every
//! registered feature (first match wins), then `draw::dispatch`, then
//! `calc::dispatch`. A feature therefore must only claim command names it
//! owns (prefix them, e.g. `SPRI_PUMP…`).

pub mod aequival_manager;
pub mod area_search;
pub mod calc_all;
pub mod check_digest;
pub mod company_catalog;
pub mod connect_crossings;
pub mod curve_svg;
pub mod delivery;
pub mod design_area;
pub mod display;
pub mod dry;
pub mod dry_valves;
pub mod find;
pub mod fittings3d;
pub mod floors;
pub mod foam;
pub mod group;
pub mod hydrant;
pub(crate) mod import_export;
pub mod iso;
pub mod layout;
pub mod numbering;
pub mod options;
pub mod output_pages;
pub mod pipe_labels;
pub(crate) mod pipe_repair;
pub mod pipe_volume;
pub mod premix_manager;
pub mod progress;
pub mod protection;
pub mod pump;
pub mod pump_catalog;
pub mod spricad_import;
pub mod spricalc_export;
pub mod status;
pub mod supply_cleanup;
pub mod tables;
pub mod winsprink_export;
pub mod worst_sprinkler;

use crate::i18n::t;
use ocs_plugin_api::host::HostApi;
use ocs_plugin_api::ribbon::{IconKind, ModuleEvent, RibbonItem, ToolDef};

/// Ribbon group a feature's tool goes into.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group {
    /// "Project (Projekt)".
    Project,
    /// "Draw (Zeichnen)".
    Draw,
    /// "Calculate (Berechnen)".
    Calculate,
    /// "Catalogs (Kataloge)": pump catalog, symbol libraries, tables.
    Catalogs,
}

impl Group {
    /// Ribbon group title. Groups listed in [`Group::ORDER`] that only
    /// features fill are appended after the built-in groups.
    pub fn title(self) -> &'static str {
        match self {
            Group::Project => t("ribbon.group.project"),
            Group::Draw => t("ribbon.group.draw"),
            Group::Calculate => t("ribbon.group.calculate"),
            Group::Catalogs => t("ribbon.group.catalogs"),
        }
    }

    /// Order of feature-only groups after the built-in ones.
    pub const ORDER: [Group; 4] = [
        Group::Project,
        Group::Draw,
        Group::Calculate,
        Group::Catalogs,
    ];
}

/// One ribbon tool contributed by a feature.
pub struct Tool {
    /// Target group.
    pub group: Group,
    /// Command the tool runs (also the tool id).
    pub command: &'static str,
    /// Catalog key (`ribbon.<command>`) of the label under/next to the icon.
    pub label: &'static str,
    /// SVG icon bytes (`include_bytes!("../../icons/<name>.svg")`, OCS style:
    /// 24×24, stroke `#B4B6B9` 1.625, accent `#6DB7ED`).
    pub icon: &'static [u8],
    /// Large tool (icon above label) instead of a labelled small tool.
    pub large: bool,
}

impl Tool {
    /// The ribbon item for this tool.
    pub fn item(&self) -> RibbonItem {
        let def = ToolDef {
            id: self.command,
            label: t(self.label),
            icon: IconKind::Svg(self.icon),
            event: ModuleEvent::Command(self.command.to_string()),
        };
        if self.large {
            RibbonItem::LargeTool(def)
        } else {
            RibbonItem::LabeledTool(def)
        }
    }
}

/// A registered feature.
pub struct Feature {
    /// Short name for diagnostics.
    pub name: &'static str,
    /// Command names (first token of the command line) this feature handles,
    /// including its internal `_APPLY` commands.
    pub commands: &'static [&'static str],
    /// Handle one command line whose first token is in `commands`.
    pub dispatch: fn(&mut dyn HostApi, &str) -> bool,
    /// Ribbon tools.
    pub tools: &'static [Tool],
}

/// Every registered feature, in ribbon order within each group.
/// **Add one line per feature.**
pub static FEATURES: &[&Feature] = &[
    &aequival_manager::FEATURE,
    &calc_all::FEATURE,
    &area_search::FEATURE,
    &company_catalog::FEATURE,
    &connect_crossings::FEATURE,
    &delivery::FEATURE,
    &design_area::FEATURE,
    &display::FEATURE,
    &find::FEATURE,
    &floors::FEATURE,
    &pipe_labels::FEATURE,
    &fittings3d::FEATURE,
    &foam::FEATURE,
    &group::FEATURE,
    &hydrant::FEATURE,
    &import_export::FEATURE,
    &layout::FEATURE,
    &iso::FEATURE,
    &numbering::FEATURE,
    &options::FEATURE,
    &pipe_volume::FEATURE,
    &premix_manager::FEATURE,
    &output_pages::FEATURE,
    &protection::FEATURE,
    &pump::FEATURE,
    &pump_catalog::FEATURE,
    &spricalc_export::FEATURE,
    &supply_cleanup::FEATURE,
    &winsprink_export::FEATURE,
    &spricad_import::FEATURE,
    &status::FEATURE,
    &tables::FEATURE,
    &worst_sprinkler::FEATURE,
];

/// Dispatch `cmd` to the feature that owns its first token.
pub fn dispatch(host: &mut dyn HostApi, cmd: &str) -> bool {
    let decoded = crate::command_line::decode(cmd);
    let cmd = decoded.as_str();
    let Some(name) = cmd.split_whitespace().next() else {
        return false;
    };
    FEATURES
        .iter()
        .find(|feature| feature.commands.contains(&name))
        .is_some_and(|feature| (feature.dispatch)(host, cmd))
}

/// Ribbon items features contribute to `group`, in registration order.
pub fn tools_for(group: Group) -> Vec<RibbonItem> {
    FEATURES
        .iter()
        .flat_map(|feature| feature.tools.iter())
        .filter(|tool| tool.group == group)
        .map(Tool::item)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_names_are_unique_and_prefixed() {
        let mut seen = std::collections::BTreeSet::new();
        for feature in FEATURES {
            for command in feature.commands {
                assert!(
                    command.starts_with("SPRI_"),
                    "{}: command {command} must start with SPRI_",
                    feature.name
                );
                assert!(
                    seen.insert(*command),
                    "{}: command {command} is registered twice",
                    feature.name
                );
            }
            for tool in feature.tools {
                assert!(
                    feature.commands.contains(&tool.command),
                    "{}: ribbon tool {} runs a command the feature does not own",
                    feature.name,
                    tool.command
                );
            }
        }
    }
}
