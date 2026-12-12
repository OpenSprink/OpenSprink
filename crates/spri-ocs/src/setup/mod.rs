//! Drawing setup: layers, blocks, text styles and the `SPRI_PROJECT`
//! dialog.
//!
//! * [`bootstrap()`] creates the Sprinkler layer scheme, the label text style,
//!   the symbol linetypes and the symbol blocks (`SPRI_SYM_<LIB>_<ROLE>` plus
//!   the older `SPRI_SPRINKLER`, `SPRI_SUPPLY`, `SPRI_VALVE`) idempotently.
//! * [`dialog`] holds the project dialog, its plugin-only settings and the pure
//!   validation/parse logic.
//! * [`command`] wires both to the `SPRI_SETUP` and `SPRI_PROJECT` commands.

pub mod bootstrap;
pub mod command;
pub mod dialog;

pub use bootstrap::{
    block_name, bootstrap, canonical_block_name, layer_for_role, BootstrapReport, LayerSpec,
    SetupError, BLOCK_SPRINKLER, BLOCK_SUPPLY, BLOCK_VALVE, LAYERS, LINETYPE_DASHDOT,
    LINETYPE_DASHED, LINETYPE_DOTTED, PLUGIN_ROLES, TEXT_STYLE,
};
pub use command::{
    apply_project_command, current_state, default_values, persist_to_drawing, run_project_command,
    run_setup_command, set_current_state, sync_session_from_drawing, take_open_protection,
    ProjectPage, ProjectWindow, SETTINGS_KEY,
};
pub use dialog::{
    default_pipe_series_id, design_basis_dialog, parse_header_submitted, parse_submitted,
    project_dialog, validate, PluginSettings, Standard, SystemType, Units, ValidationError,
};
