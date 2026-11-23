//! `SPRI_EXPORT_SPRICALC` — write the gathered project as SpriCalc input.
//!
//! This is the plugin front end of [`spri_io::export::dat`]: it uses the one
//! drawing → model path ([`crate::calc::gather`]) and writes `Sprink.dat`
//! (+ `PumpeAkt.DAT`) plus a `README.txt` with the run steps into a folder.
//! The calculation program runs on that folder and writes its result back
//! as `WASSER.DAT`, which can be compared with our engine.
//!
//! No drawing data is modified, so the command needs no undo group.

use std::path::PathBuf;

use ocs_plugin_api::host::HostApi;
use spri_io::export::dat::{export_project, ExportOptions};

use crate::features::Feature;
use crate::i18n::{t, tf};

/// Feature registration (ribbon **Calculate** group).
pub static FEATURE: Feature = Feature {
    name: "spricalc_export",
    commands: &["SPRI_EXPORT_SPRICALC"],
    dispatch,
    // Reached through the Project group's Import/Export; no ribbon tool of its own.
    //
    tools: &[],
};

/// `SPRI_EXPORT_SPRICALC [folder]`; without a folder the export goes next to
/// the drawing into `SpricalcExport`.
pub fn dispatch(host: &mut dyn HostApi, cmd: &str) -> bool {
    let Some(rest) = cmd.strip_prefix("SPRI_EXPORT_SPRICALC") else {
        return false;
    };
    if rest
        .chars()
        .next()
        .is_some_and(|character| !character.is_whitespace())
    {
        return false;
    }
    let folder = first_argument(rest).map(PathBuf::from);
    match export(host, folder) {
        Ok(()) => {}
        Err(error) => host.push_error(&tf("spricalc.failed", &[("error", &error)])),
    }
    true
}

/// First command argument, supporting one Windows/Unix quoted path.
pub(crate) fn first_argument(text: &str) -> Option<String> {
    let text = text.trim_start();
    if text.is_empty() {
        return None;
    }
    if let Some(rest) = text.strip_prefix('"') {
        return rest.split_once('"').map(|(path, _)| path.to_string());
    }
    text.split_whitespace().next().map(str::to_string)
}

fn export(host: &mut dyn HostApi, folder: Option<PathBuf>) -> Result<(), String> {
    let dir = match folder {
        Some(dir) => dir,
        None => {
            let drawing = host
                .document_path(host.tab_id())
                .ok_or_else(|| t("spricalc.no_path").to_string())?;
            drawing
                .parent()
                .unwrap_or_else(|| std::path::Path::new("."))
                .join("SpricalcExport")
        }
    };
    let gathered = crate::calc::gather(host).map_err(|error| error.to_string())?;
    let report = export_project(&gathered.project, &dir, ExportOptions::default())
        .map_err(|error| error.to_string())?;
    let files = report.files.len();
    host.push_info(&tf(
        "spricalc.exported",
        &[("count", &files), ("dir", &dir.display().to_string())],
    ));
    for note in &report.notes {
        host.push_info(&tf("spricalc.note", &[("note", note)]));
    }
    Ok(())
}
