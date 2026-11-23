# Adding a feature to the OCS sprinkler plugin (`crates/spri-ocs`)

Read this before writing plugin code. The layout keeps independent features in their own files, so several
contributors can work at the same time.

## 1. Where a feature lives
- One module per feature: `crates/spri-ocs/src/features/<name>.rs` (or `features/<name>/mod.rs` + sub-files).
- Register it with **one line** in `features/mod.rs`: `pub mod <name>;` and `&<name>::FEATURE,` in `FEATURES`.
  That is the only shared-file edit a feature needs. Re-read `features/mod.rs` right before editing it (others add lines too).
- The module exports
  ```rust
  pub static FEATURE: Feature = Feature {
      name: "pumps",
      commands: &["SPRI_PUMP", "SPRI_PUMP_APPLY"],   // every command name (first token) you handle, all SPRI_-prefixed
      dispatch,                                      // fn(&mut dyn HostApi, &str) -> bool
      tools: &[Tool { group: Group::Draw, command: "SPRI_PUMP", label: "ribbon.pump",   // catalog key
                      icon: include_bytes!("../../icons/pump.svg"), large: false }],
  };
  ```
  Groups: `Project`, `Draw`, `Calculate`, `Catalogs`. A new icon goes to `crates/spri-ocs/icons/<name>.svg`
  (24×24 viewBox, stroke `#B4B6B9` width 1.625, accent `#6DB7ED`, no fill except accents; copy an existing icon's style).
- Tests: unit tests inside your module (`#[cfg(test)] mod tests`), end-to-end tests in a **new** file
  `crates/spri-ocs/tests/<name>.rs` using the headless host:
  ```rust
  #[path = "../examples/support/mod.rs"] mod support;
  let mut host = support::build_tree().expect("tree demo");   // or support::HeadlessHost::new()
  assert!(spri_ocs::SpriPlugin::new().dispatch(&mut host, "SPRI_…"));  // via BuiltinPlugin
  ```
  Do not add tests to the shared `draw/tests.rs` / `calc/tests.rs`.

## 2. OCS rules that bite
- **Dialogs are non-blocking** (`HostApi::show_dialog` returns `Cancelled` immediately). A command that needs input is an
  `InteractiveCommand` whose `modal_dialog()` returns `Some(DialogDef)` while pending and whose `on_dialog_response()`
  returns the next step; finish with `CommandStep::Dispatch("SPRI_<X>_APPLY <payload>")` and do the work in the
  `_APPLY` handler. Example: `draw/symbols.rs` `PointSymbolCommand`, `draw/supply.rs`. Start it with
  `host.start_interactive(Box::new(cmd))`.
- **Selections:** `is_selection_gathering() = true` + `accepts_drag_selection() = true`; the host calls
  `on_selection_complete(all_selected)` after **every** pick/window. Store the handles, return `CommandStep::NeedPoint`,
  and dispatch in `on_enter()`. Never dispatch from `on_selection_complete` (that ends the command after one pick).
- Every user-visible change in one `host.begin_undo_group("SPRI: …")` / `end_undo_group()` pair.
- Messages: `host.push_info(&tf("area.some_key", &[("n", &n)]))`, errors `host.push_error`. **No bilingual literals**:
  every user-visible string is a catalog key (section 6), command names (`SPRI_*`) stay English and unchanged.
- After any `…_APPLY` command `lib.rs` refreshes the dock panel automatically.

## 3. Data: where things are stored
- **Project record** (whole model incl. results): `persist::load_project(host)` / `persist::save_project(host, &project)`.
  `spri_model::Project` is the truth for the calculation.
- **Per-element stamps** (XDATA on each LINE/INSERT): `persist::read_stamp` / `write_stamp` with `EntityStamp::{Pipe,
  Emitter, Supply, Valve, Area, Result}`. New per-element values go into the stamp's `extra: BTreeMap<String,String>` map
  with a short key you document in your module (old drawings simply lack the key: always have a default). Changing the
  stamp structs themselves needs a maintainer review.
- **`crate::calc::gather(host)` is the only drawing → model path.** Never write your own stamp-to-network loop;
  if you need the network (search, labels, checks), call it (it returns the project, the entity map and topology issues).
- The calculation gathers the drawing into a `Project` in `calc/mod.rs` (`gather…`). If your feature adds model data, add
  a small `pub fn apply_to_project(host, &mut Project)` hook in your module and ask the maintainers to call it from
  the gather step (report it; do not edit `calc/mod.rs` yourself unless your change needs it).
- New model fields (`crates/spri-model`): additive only, `#[serde(default)]`, documented with units; validation in
  `spri-model/src/validation.rs`; calculation support in `spri-calc/src/build.rs`. These crates are shared: re-read before
  editing, keep edits local to your new fields/functions.

## 4. Drawing helpers (crate-internal, use them instead of copying)
- `draw::symbols::snap_onto_pipe(host, point, "SPRI_X")` → `(location, rotation)`: snaps to a pipe end or splits the pipe.
- `draw::symbols::find_pipe_at`, `project_library(host)`, `insert_scale(library)`, `new_insert(block, layer, point, rot, scale)`,
  `setup::block_name(library, role)`, roles in `spri_symbols::SymbolRole`.
- `draw::pipes::add_stamped_pipe_line(host, a, b, stamp)`.
- Layers: `setup::LAYERS` (new layers are added there only after review).

## 5. Quality bar (every pull request is reviewed against it)
- No `unwrap()`/`expect()` outside tests; errors as `Result` with `thiserror` enums or the existing `DrawError`.
- No duplicated logic: if you need something another module has privately, make it `pub(crate)` with a doc comment,
  don't copy it. Dialog values: `crate::dialog_values::{number, flag, choice_index, text}`. Symbol → CAD entities:
  `crate::setup::bootstrap::symbol_entities`.
  don't copy it.
- Units in names (`_m`, `_bar`, `_lpm`) or types; SI inside, display units only at the UI.
- Small functions; doc comment on every pub item; tests that would fail if the feature broke (no tolerance chosen to
  pass).
- Gates (as in CI): `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`,
  `cargo test --workspace`.

## 6. Languages (`crate::i18n`) and display units (`crate::units`)

### Message catalogs
- Every user-visible string (ribbon labels, dialog titles/labels/options, panel rows, command-line messages, labels in the
  drawing, report headings) is looked up by key: `t("key") -> &'static str`, `tf("key", &[("name", &value)]) -> String`
  with `{name}` placeholders. Lookup order: chosen language, then English, then the key itself.
- Catalogs are TOML files `crates/spri-ocs/i18n/<code>.toml` (one `key = "text"` per line, `#` comments, `\n` and `\"`
  escapes) embedded with `include_str!`. Keys are `<module>.<topic>` (`ribbon.pump`, `dialog.design_area_m`,
  `report.no_results`). Tool labels in `Tool.label` are keys (`ribbon.<command>`), resolved when the ribbon is built.
- Keep **German technical terms** in `de.toml` (Wirkfläche, Einspeisung, Rohrleitung, ...). A message may be translated
  freely but must use the same `{placeholders}` as the English one (a unit test checks both this and that every key
  exists in every shipped language).
- **Adding a language**: copy `i18n/en.toml` to `i18n/<code>.toml`, translate the values, set `lang.name = "<own name>"`,
  and add `("<code>", include_str!("../i18n/<code>.toml"))` to `i18n::SHIPPED`. Without code changes a user can drop the
  same file into `~/.config/OpenSprink/i18n/<code>.toml`: it is offered in `SPRI_OPTIONS`, and keys it defines override
  the shipped language of the same code (missing keys fall back to English).
- The language is a per-user setting (`~/.config/OpenSprink/settings.toml`: `language = "de"`), default from `LC_ALL`/`LANG`
  (`de...` selects German, everything else English); change it with `SPRI_OPTIONS`. Messages and dialogs switch
  immediately, the ribbon (built once at load) after restarting Open CAD Studio. Tests never read the environment: the
  language stays English unless a test calls `i18n::set_language`; use `tf_in("de", ...)` for German assertions.
- Do not put catalog text into persisted data (stamps, project record, layer/block names): those stay language neutral.
  Exception: the *descriptions* of the setup layers, linetypes and the legacy block come from the catalog
  (`setup.layer.*`, `setup.linetype.*`, `setup.block.legacy`) in the language active when `SPRI_SETUP` creates them;
  they are created once per drawing and are not rewritten when the language changes later (names never change).

### Display units
- The model and every stored value stay SI. `PluginSettings.units` (`Metric` / `Us`, per project) only changes the UI:
  `crate::units::Units::{to_display, from_display, format, format_value, unit}` for the quantities in `units::Quantity`
  (pressure bar/psi, flow l/min/gpm, length m/ft, diameter mm/in, velocity m/s / ft/s, density mm/min / gpm/ft²,
  area m²/ft², volume m³/gal, friction gradient bar/m / psi/ft) and `k_factor_to_display/from_display(n, k)` for
  `Q = K·p^n` (US factor 14.417 for n = 0.5, the customary rounded value is 14.4). Exact NIST factors live in
  `units.rs` only.
- Dialogs: build numeric controls with `units::number_control` and a label from `units::unit_label("key", units, q)`
  (catalog text `"Design area ({unit}):"`), read them with `dialog_values::number_si(values, id, units, q)`.
  Offer an `_in(units, ...)` variant next to a dialog function so tests can run it with explicit units.
- Messages: put no unit text after a value in the catalog; pass `units.format(q, si, decimals)` as the value.
  Validation errors that quote a limit use `units::shown(q, si)` (value + unit in the session units) or
  `units::current_unit(q)`. Command-line arguments (`SPRI_SUPPLY ...`, `SPRI_PIPE ...`) stay SI and their errors say so.
- Reports: the HTML/PDF chart axes, the CSV exports (`pipes_csv_in`, `sprinklers_csv_in`, unit in every header) and
  the pump catalog editor (flow, head bar/psi or m/ft water column, speed 1/min or rpm) follow the display units.
