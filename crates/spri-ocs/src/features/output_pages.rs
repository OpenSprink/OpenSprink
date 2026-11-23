//! Output-page flags exposure.
//!
//! The report already owns the ten `Flag_1..10` switches
//! ([`crate::calc::report_pages::ReportOptions`], stored as
//! `ocs.report.pages` in the project record and edited in the export dialog).
//! This module adds no second flag model: it only prints the same ten flags
//! and titles on the command line (`SPRI_PAGES`) and feeds the dock panel.

use crate::i18n::{t, tf};
use ocs_plugin_api::host::HostApi;
use spri_model::Project;

use crate::calc::report_pages::{ReportOptions, PAGE_FLAG_COUNT};
use crate::features::Feature;

/// The feature registration consumed by [`crate::features::FEATURES`].
pub static FEATURE: Feature = Feature {
    name: "output_pages",
    commands: &["SPRI_PAGES"],
    dispatch,
    // Reached through the Project group's Import/Export (output pages: the export
    // dialog); no ribbon tool of its own.
    tools: &[],
};

/// Dispatch this feature's commands.
pub fn dispatch(host: &mut dyn HostApi, cmd: &str) -> bool {
    if cmd.split_whitespace().next() != Some("SPRI_PAGES") {
        return false;
    }
    show(host);
    true
}

/// Print the ten page flags of the drawing's output definition.
pub fn show(host: &mut dyn HostApi) {
    let project = crate::persist::load_project(host).ok().flatten();
    for line in flag_lines(project.as_ref()) {
        host.push_info(&line);
    }
}

/// One line per page flag: on/off, flag number and page title.
pub fn flag_lines(project: Option<&Project>) -> Vec<String> {
    let options = project.map(ReportOptions::from_project).unwrap_or_default();
    let mut lines = vec![t("pages.heading").to_string()];
    for flag in 1..=PAGE_FLAG_COUNT {
        lines.push(tf(
            "pages.flag",
            &[
                (
                    "state",
                    &if options.page_enabled(flag) {
                        t("common.on")
                    } else {
                        t("common.off")
                    },
                ),
                ("flag", &flag),
                ("title", &ReportOptions::page_title(flag)),
            ],
        ));
    }
    lines
}

/// Titles of the enabled pages, for the dock panel.
pub fn enabled_titles(project: &Project) -> Vec<String> {
    let options = ReportOptions::from_project(project);
    (1..=PAGE_FLAG_COUNT)
        .filter(|flag| options.page_enabled(*flag))
        .map(|flag| ReportOptions::page_title(flag).to_string())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calc::report_pages::{DEFAULT_PAGE_FLAGS, PAGE_FLAG_COUNT};

    #[test]
    fn command_prints_every_flag_with_parity_c_titles() {
        let lines = flag_lines(None);
        assert_eq!(lines.len(), PAGE_FLAG_COUNT + 1);
        assert_eq!(lines[1], "on  Flag_1  Summary sheet");
        assert_eq!(lines[2], "on  Flag_2  Detailed worksheet");
        assert_eq!(lines[3], "off  Flag_3  Node analysis");
        let enabled = DEFAULT_PAGE_FLAGS.iter().filter(|flag| **flag).count();
        assert_eq!(
            lines.iter().filter(|line| line.starts_with("on ")).count(),
            enabled
        );
    }

    #[test]
    fn stored_flags_are_read_and_not_recomputed() {
        let mut project = Project::new();
        let mut options = ReportOptions::default();
        options.set_page_enabled(2, false);
        options.set_page_enabled(3, true);
        options.store_in_project(&mut project);
        let lines = flag_lines(Some(&project));
        assert!(lines[2].starts_with("off  Flag_2"), "{}", lines[2]);
        assert!(lines[3].starts_with("on  Flag_3"), "{}", lines[3]);
        let titles = enabled_titles(&project);
        assert!(titles.contains(&"Node analysis".to_string()));
        assert!(!titles.contains(&"Detailed worksheet".to_string()));
    }
}
