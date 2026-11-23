//! Report page model and cover/diagram content.
//!
//! The report is a sequence of pages, not one continuous
//! document: cover, pressure-loss table pages with exactly
//! 30 rows, optional lists and the pump diagram. Page selection is the
//! ten-element flag vector `Flag_1…Flag_10` in the order
//! below. The flags and the start page live in
//! the project record (`Project::legacy`, additive and lossless), so old
//! drawings default to the default page set.
//!
//! HTML and PDF both walk [`page_plan`]; neither renderer owns a page count of
//! its own.

use std::collections::HashMap;

use ocs_plugin_api::dialog::{DialogControl, DialogValue};
use serde_json::{json, Value};
use spri_model::Project;

use crate::i18n::t;
use crate::units::{Quantity, Units};

/// Number of page flags (`Flag_1…Flag_10`).
pub const PAGE_FLAG_COUNT: usize = 10;

/// Rows on one printed pressure-loss page: strictly 30, no strand keeping.
///
pub const TABLE_ROWS_PER_PAGE: usize = 30;

/// Default page selection (`[AUSGABE] OutputPages`): cover, table, equivalent lengths,
/// diagram, fittings, pipe lengths and pipe lists on;
/// the NFPA node/pipe and pump-curve table pages off.
///
pub const DEFAULT_PAGE_FLAGS: [bool; PAGE_FLAG_COUNT] = [
    true,  // Flag_1 Projektdaten und Ergebnisse (cover)
    true,  // Flag_2 Tabelle mit Berechnungsdaten (pressure-loss table)
    false, // Flag_3 NFPA node list
    false, // Flag_4 NFPA pipe list
    true,  // Flag_5 Äquivalentlängentabelle
    true,  // Flag_6 Pumpenkennlinie Grafik (diagram)
    false, // Flag_7 Pumpenkennlinien Tabelle
    true,  // Flag_8 Formstücke
    true,  // Flag_9 Rohrlängen
    true,  // Flag_10 Rohrlisten
];

/// Display rules of the printed report values ("System Data"
/// dialog): the report lines "Flow Rate Q_Strang: Minimum Flow Rate 0.1" and
/// "Hide Values below the Accuracy Threshold".
///
///
/// The calculation itself never hides or zeroes a value: the
/// solved flows stay exact so every node's mass balance closes
/// ([`spri_calc`](crate) `solve`). Only the **printed** number is a display
/// decision; these are the defaults:
///
/// * accuracy threshold flow **0.100 l/min**, pressure **0.001 bar** — a
///   smaller magnitude is the value 0 within the accuracy;
/// * "Hide Values below the Accuracy Threshold" **off** — such a value prints
///   as `0.0` (not blank);
/// * "Print all values without sign" **off** — a real reverse flow keeps
///   its sign (a printed `-0,0000` is a real reverse flow of about 11 l/min);
/// * "Print Values = 0.0 as Space" **on** — a printed zero is a blank cell,
///   which is what the report prints on closed branches.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ReportDisplay {
    /// Flow accuracy threshold (Genauigkeit Durchfluss), l/min.
    flow_accuracy_l_min: f64,
    /// Pressure accuracy threshold (Genauigkeit Druck), bar.
    pressure_accuracy_bar: f64,
    /// Hide values below the accuracy threshold instead of printing zero.
    hide_below_accuracy: bool,
    /// Print every value positively (drop the sign).
    always_positive: bool,
    /// Print a value of 0.0 as a blank cell.
    zero_as_space: bool,
    /// Leave pipes shorter than [`ReportDisplay::min_pipe_length_m`] out of the pipe list.
    suppress_short_pipes: bool,
    /// Shortest pipe printed when short pipes are suppressed, m.
    min_pipe_length_m: f64,
    /// Print the supply pipes (Zuleitung) before the others.
    supply_pipes_first: bool,
    /// Print the flow-time column.
    show_flow_times: bool,
    /// Decimal places of the printed K factor ("Number of decimal places of the
    /// K factor").
    k_decimals: usize,
    /// Tint the flow (Q_Strang), total pressure loss and velocity cells by their share of the
    /// column's largest value ("Colour in the report: percentage for ...").
    percent_flow: bool,
    percent_loss: bool,
    percent_velocity: bool,
    /// Height-coordinate comparison tolerance, m ("Toleranz bei Vergleich der
    /// Höhenkoordinaten", 0.02 recommended): the network check reports pipe ends one above the
    /// other closer than this that are not connected.
    height_tolerance_m: f64,
    /// Print the compact PDF layout (summary page, nine-column pipe table) instead of the
    /// full layout.
    compact_layout: bool,
}

impl Default for ReportDisplay {
    fn default() -> Self {
        Self {
            flow_accuracy_l_min: 0.1,
            pressure_accuracy_bar: 0.001,
            hide_below_accuracy: false,
            always_positive: false,
            zero_as_space: true,
            suppress_short_pipes: false,
            min_pipe_length_m: 0.05,
            supply_pipes_first: false,
            show_flow_times: true,
            k_decimals: 1,
            percent_flow: true,
            percent_loss: true,
            percent_velocity: true,
            height_tolerance_m: 0.02,
            compact_layout: false,
        }
    }
}

impl ReportDisplay {
    /// Set the flow accuracy threshold in l/min (negative/NaN ignored).
    pub fn set_flow_accuracy_l_min(&mut self, value: f64) {
        if value.is_finite() && value >= 0.0 {
            self.flow_accuracy_l_min = value;
        }
    }

    /// Set the pressure accuracy threshold in bar (negative/NaN ignored).
    pub fn set_pressure_accuracy_bar(&mut self, value: f64) {
        if value.is_finite() && value >= 0.0 {
            self.pressure_accuracy_bar = value;
        }
    }

    /// Set "hide values below the accuracy threshold".
    pub fn set_hides_below_accuracy(&mut self, hide: bool) {
        self.hide_below_accuracy = hide;
    }

    /// Set "always print out values positively".
    /// Whether the PDF uses the compact layout.
    pub fn compact_layout(&self) -> bool {
        self.compact_layout
    }

    /// Choose the compact (`true`) or the full PDF layout.
    pub fn set_compact_layout(&mut self, compact: bool) {
        self.compact_layout = compact;
    }

    pub fn set_prints_positively(&mut self, positive: bool) {
        self.always_positive = positive;
    }

    /// Set "print values = 0.0 as space".
    pub fn set_prints_zero_as_space(&mut self, as_space: bool) {
        self.zero_as_space = as_space;
    }

    /// Set "suppress short pipes".
    pub fn set_suppresses_short_pipes(&mut self, suppress: bool) {
        self.suppress_short_pipes = suppress;
    }

    /// Set the shortest printed pipe in m (negative/NaN ignored).
    pub fn set_min_pipe_length_m(&mut self, value: f64) {
        if value.is_finite() && value >= 0.0 {
            self.min_pipe_length_m = value;
        }
    }

    /// Set "print supply pipes first".
    pub fn set_supply_pipes_first(&mut self, first: bool) {
        self.supply_pipes_first = first;
    }

    /// Set "show flow times".
    pub fn set_shows_flow_times(&mut self, show: bool) {
        self.show_flow_times = show;
    }

    /// Whether a pipe of `length_m` is printed in the pipe list.
    pub fn prints_pipe(self, length_m: f64) -> bool {
        // An unknown length (NaN) is printed, never silently dropped.
        !self.suppress_short_pipes || length_m.is_nan() || length_m >= self.min_pipe_length_m
    }

    /// Whether supply pipes are printed first.
    pub fn supply_pipes_first(self) -> bool {
        self.supply_pipes_first
    }

    /// Decimal places of the printed K factor.
    pub fn k_decimals(self) -> usize {
        self.k_decimals
    }

    /// Set the decimal places of the printed K factor (0…4).
    pub fn set_k_decimals(&mut self, decimals: usize) {
        self.k_decimals = decimals.min(4);
    }

    /// Whether the flow, pressure-loss and velocity cells are tinted by their share
    /// (`[flow, loss, velocity]`).
    pub fn percent_tints(self) -> [bool; 3] {
        [self.percent_flow, self.percent_loss, self.percent_velocity]
    }

    /// Set the percentage tints (`[flow, loss, velocity]`).
    pub fn set_percent_tints(&mut self, tints: [bool; 3]) {
        [self.percent_flow, self.percent_loss, self.percent_velocity] = tints;
    }

    /// Height-coordinate comparison tolerance, m.
    pub fn height_tolerance_m(self) -> f64 {
        self.height_tolerance_m
    }

    /// Set the height-coordinate comparison tolerance (0…1 m).
    pub fn set_height_tolerance_m(&mut self, metres: f64) {
        if metres.is_finite() {
            self.height_tolerance_m = metres.clamp(0.0, 1.0);
        }
    }

    /// Whether the flow-time column is printed.
    pub fn shows_flow_times(self) -> bool {
        self.show_flow_times
    }

    /// The number to print for `si` in `quantity`: `None` = blank cell.
    ///
    /// Applies the accuracy threshold of flow and pressure only (no other
    /// quantity has one in the dialog), then the sign and zero rules.
    fn printed(self, quantity: Quantity, si: f64) -> Option<f64> {
        if !si.is_finite() {
            return None;
        }
        let threshold = match quantity {
            Quantity::Flow => Some(self.flow_accuracy_l_min),
            Quantity::Pressure => Some(self.pressure_accuracy_bar),
            _ => None,
        };
        let magnitude = si.abs();
        let value = if threshold.is_some_and(|threshold| magnitude < threshold) {
            if self.hide_below_accuracy {
                return None;
            }
            0.0
        } else if self.always_positive {
            magnitude
        } else {
            si
        };
        Some(value)
    }

    /// Printed display value of `si` in `quantity` with `decimals` digits, no
    /// unit symbol; `""` (blank cell) when the display rule hides the value.
    ///
    /// The one place the report and every export format turn a solved value
    /// into a printed number ([`crate::units::format_number`] stays the one
    /// number formatter below this).
    pub fn format_value(
        self,
        units: Units,
        quantity: Quantity,
        si: f64,
        decimals: usize,
    ) -> String {
        let Some(value) = self.printed(quantity, si) else {
            return String::new();
        };
        // "Leave zero values blank" is about the *printed* number: a value
        // that rounds to zero at the printed precision (`-0.0000`, `0.00`) is
        // a blank cell, which is what the report prints on closed
        // branches and why the solver no longer has to clamp them.
        let scale = 10f64.powi(i32::try_from(decimals).unwrap_or(0));
        if self.zero_as_space && (units.to_display(quantity, value) * scale).round() == 0.0 {
            return String::new();
        }
        units.format_value(quantity, value, decimals)
    }
}

impl std::fmt::Display for ReportDisplay {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "flow<{} l/min pressure<{} bar hide={} positive={} zero_as_space={} \
             short_pipes<{}{} supply_first={} flow_times={}",
            self.flow_accuracy_l_min,
            self.pressure_accuracy_bar,
            self.hide_below_accuracy,
            self.always_positive,
            self.zero_as_space,
            if self.suppress_short_pipes {
                ""
            } else {
                "off:"
            },
            self.min_pipe_length_m,
            self.supply_pipes_first,
            self.show_flow_times
        )
    }
}

/// Page selection, start pages and value-display rules of a printed report.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ReportOptions {
    /// First page of the calculation results (`ProjectHeader::results_start_page`).
    results_start_page: u32,
    /// First page of the pipe list (`ProjectHeader::pipe_list_start_page`).
    pipe_list_start_page: u32,
    /// On/off flag per page list entry (`Flag_1…Flag_10`).
    pages: [bool; PAGE_FLAG_COUNT],
    /// Display rules of the printed values ("System Data").
    display: ReportDisplay,
}

impl Default for ReportOptions {
    fn default() -> Self {
        Self {
            results_start_page: 1,
            pipe_list_start_page: 1,
            pages: DEFAULT_PAGE_FLAGS,
            display: ReportDisplay::default(),
        }
    }
}

impl ReportOptions {
    /// The value-display rules of the printed report.
    pub fn display(&self) -> ReportDisplay {
        self.display
    }

    /// Set the value-display rules of the printed report.
    pub fn set_display(&mut self, display: ReportDisplay) {
        self.display = display;
    }

    /// Read the options from the project record (page flags, start pages and
    /// the value-display rules); missing keys use the shipped defaults (old
    /// drawings stay valid).
    pub fn from_project(project: &Project) -> Self {
        let mut options = Self::default();
        // Migration only: the typed header fields are the source. A record
        // written before those fields existed still carries the
        // old legacy key; read it once while the typed field is default.
        let legacy_start = project
            .legacy
            .get("ocs.report.start_page")
            .and_then(Value::as_u64)
            .and_then(|start| u32::try_from(start).ok())
            .filter(|start| *start > 0);
        let typed_results = u32::try_from(project.header.results_start_page)
            .ok()
            .filter(|page| *page > 0)
            .unwrap_or(1);
        let typed_pipe_list = u32::try_from(project.header.pipe_list_start_page)
            .ok()
            .filter(|page| *page > 0)
            .unwrap_or(1);
        options.results_start_page = if typed_results == 1 {
            legacy_start.unwrap_or(typed_results)
        } else {
            typed_results
        };
        options.pipe_list_start_page = if typed_pipe_list == 1 {
            legacy_start.unwrap_or(typed_pipe_list)
        } else {
            typed_pipe_list
        };
        if let Some(flags) = project
            .legacy
            .get("ocs.report.pages")
            .and_then(Value::as_array)
        {
            for (index, flag) in flags.iter().take(PAGE_FLAG_COUNT).enumerate() {
                if let Some(value) = flag.as_bool() {
                    options.pages[index] = value;
                }
            }
        }
        if let Some(display) = project
            .legacy
            .get("ocs.report.display")
            .and_then(Value::as_object)
        {
            let number = |key: &str| display.get(key).and_then(Value::as_f64);
            let flag = |key: &str| display.get(key).and_then(Value::as_bool);
            if let Some(value) = number("flow_accuracy_l_min") {
                options.display.set_flow_accuracy_l_min(value);
            }
            if let Some(value) = number("pressure_accuracy_bar") {
                options.display.set_pressure_accuracy_bar(value);
            }
            if let Some(value) = flag("hide_below_accuracy") {
                options.display.set_hides_below_accuracy(value);
            }
            if let Some(value) = flag("always_positive") {
                options.display.set_prints_positively(value);
            }
            if let Some(value) = flag("zero_as_space") {
                options.display.set_prints_zero_as_space(value);
            }
            if let Some(value) = flag("suppress_short_pipes") {
                options.display.set_suppresses_short_pipes(value);
            }
            if let Some(value) = number("min_pipe_length_m") {
                options.display.set_min_pipe_length_m(value);
            }
            if let Some(value) = flag("supply_pipes_first") {
                options.display.set_supply_pipes_first(value);
            }
            if let Some(value) = flag("show_flow_times") {
                options.display.set_shows_flow_times(value);
            }
            if let Some(value) = number("k_decimals") {
                options
                    .display
                    .set_k_decimals(value.max(0.0).round() as usize);
            }
            let mut tints = options.display.percent_tints();
            for (slot, key) in
                tints
                    .iter_mut()
                    .zip(["percent_flow", "percent_loss", "percent_velocity"])
            {
                if let Some(value) = flag(key) {
                    *slot = value;
                }
            }
            options.display.set_percent_tints(tints);
            if let Some(value) = number("height_tolerance_m") {
                options.display.set_height_tolerance_m(value);
            }
            if let Some(value) = flag("compact_layout") {
                options.display.set_compact_layout(value);
            }
        }
        options
    }

    /// Persist the options in the project record: start pages into the typed
    /// header fields, page flags and the value-display rules into
    /// [`Project::legacy`]. The old `ocs.report.start_page` key is removed,
    /// never written again.
    pub fn store_in_project(&self, project: &mut Project) {
        project.header.results_start_page =
            i32::try_from(self.results_start_page).unwrap_or(i32::MAX);
        project.header.pipe_list_start_page =
            i32::try_from(self.pipe_list_start_page).unwrap_or(i32::MAX);
        project.legacy.remove("ocs.report.start_page");
        // The cover block is typed; drop any migrated legacy keys on save.
        project.remove_legacy_cover_keys();
        project
            .legacy
            .insert("ocs.report.pages".to_string(), json!(self.pages));
        project.legacy.insert(
            "ocs.report.display".to_string(),
            json!({
                "flow_accuracy_l_min": self.display.flow_accuracy_l_min,
                "pressure_accuracy_bar": self.display.pressure_accuracy_bar,
                "hide_below_accuracy": self.display.hide_below_accuracy,
                "always_positive": self.display.always_positive,
                "zero_as_space": self.display.zero_as_space,
                "suppress_short_pipes": self.display.suppress_short_pipes,
                "min_pipe_length_m": self.display.min_pipe_length_m,
                "supply_pipes_first": self.display.supply_pipes_first,
                "show_flow_times": self.display.show_flow_times,
                "k_decimals": self.display.k_decimals,
                "percent_flow": self.display.percent_flow,
                "percent_loss": self.display.percent_loss,
                "percent_velocity": self.display.percent_velocity,
                "height_tolerance_m": self.display.height_tolerance_m,
                "compact_layout": self.display.compact_layout,
            }),
        );
    }

    /// First printed page of the calculation results.
    pub fn results_start_page(&self) -> u32 {
        self.results_start_page
    }

    /// First printed page of the pipe list.
    pub fn pipe_list_start_page(&self) -> u32 {
        self.pipe_list_start_page
    }

    /// Whether the page selected by 1-based `flag` is printed.
    pub fn page_enabled(&self, flag: usize) -> bool {
        flag.checked_sub(1)
            .and_then(|index| self.pages.get(index))
            .copied()
            .unwrap_or(false)
    }

    /// Turn one page on/off (1-based flag, unknown flags ignored).
    pub fn set_page_enabled(&mut self, flag: usize, enabled: bool) {
        if let Some(slot) = flag
            .checked_sub(1)
            .and_then(|index| self.pages.get_mut(index))
        {
            *slot = enabled;
        }
    }

    /// Set the first printed page of the calculation results (clamped `≥ 1`).
    pub fn set_results_start_page(&mut self, page: u32) {
        self.results_start_page = page.max(1);
    }

    /// Set the first printed page of the pipe list (clamped `≥ 1`).
    pub fn set_pipe_list_start_page(&mut self, page: u32) {
        self.pipe_list_start_page = page.max(1);
    }

    /// Catalog title of a 1-based flag (verbatim German).
    pub fn page_title(flag: usize) -> &'static str {
        match flag {
            1 => t("exp.pages.cover"),
            2 => t("exp.pages.table"),
            3 => t("exp.pages.nfpa_nodes"),
            4 => t("exp.pages.nfpa_pipes"),
            5 => t("exp.pages.equivalent"),
            6 => t("exp.pages.diagram"),
            7 => t("exp.pages.pump_table"),
            8 => t("exp.pages.fittings"),
            9 => t("exp.pages.pipe_lengths"),
            10 => t("exp.pages.pipe_lists"),
            _ => "",
        }
    }

    /// Dialog controls of the output definition: the two typed start pages
    /// plus one checkbox per page.
    pub fn dialog_controls(&self) -> Vec<DialogControl> {
        let mut controls = vec![
            DialogControl::Checkbox {
                id: "report_compact_layout".to_string(),
                label: t("exp.pages.compact_layout").to_string(),
                default: self.display.compact_layout,
            },
            DialogControl::Number {
                id: "report_results_start_page".to_string(),
                label: t("exp.pages.results_start_page").to_string(),
                default: f64::from(self.results_start_page),
                min: Some(1.0),
                max: None,
                step: Some(1.0),
            },
            DialogControl::Number {
                id: "report_pipe_list_start_page".to_string(),
                label: t("exp.pages.pipe_list_start_page").to_string(),
                default: f64::from(self.pipe_list_start_page),
                min: Some(1.0),
                max: None,
                step: Some(1.0),
            },
        ];
        for flag in 1..=PAGE_FLAG_COUNT {
            controls.push(DialogControl::Checkbox {
                id: format!("report_page_{flag}"),
                label: Self::page_title(flag).to_string(),
                default: self.page_enabled(flag),
            });
        }
        // Value display ("System Data"), next to the page flags.
        controls.push(DialogControl::Number {
            id: "report_flow_accuracy".to_string(),
            label: t("exp.pages.flow_accuracy").to_string(),
            default: self.display.flow_accuracy_l_min,
            min: Some(0.0),
            max: None,
            step: Some(0.01),
        });
        controls.push(DialogControl::Number {
            id: "report_pressure_accuracy".to_string(),
            label: t("exp.pages.pressure_accuracy").to_string(),
            default: self.display.pressure_accuracy_bar,
            min: Some(0.0),
            max: None,
            step: Some(0.001),
        });
        for (id, label, value) in [
            (
                "report_hide_below_accuracy",
                "exp.pages.hide_below_accuracy",
                self.display.hide_below_accuracy,
            ),
            (
                "report_always_positive",
                "exp.pages.always_positive",
                self.display.always_positive,
            ),
            (
                "report_zero_as_space",
                "exp.pages.zero_as_space",
                self.display.zero_as_space,
            ),
            (
                "report_supply_first",
                "exp.pages.supply_first",
                self.display.supply_pipes_first,
            ),
            (
                "report_flow_times",
                "exp.pages.flow_times",
                self.display.show_flow_times,
            ),
            (
                "report_suppress_short",
                "exp.pages.suppress_short",
                self.display.suppress_short_pipes,
            ),
            (
                "report_percent_flow",
                "exp.pages.percent_flow",
                self.display.percent_flow,
            ),
            (
                "report_percent_loss",
                "exp.pages.percent_loss",
                self.display.percent_loss,
            ),
            (
                "report_percent_velocity",
                "exp.pages.percent_velocity",
                self.display.percent_velocity,
            ),
        ] {
            controls.push(DialogControl::Checkbox {
                id: id.to_string(),
                label: t(label).to_string(),
                default: value,
            });
        }
        controls.push(DialogControl::Number {
            id: "report_k_decimals".to_string(),
            label: t("exp.pages.k_decimals").to_string(),
            default: self.display.k_decimals as f64,
            min: Some(0.0),
            max: Some(4.0),
            step: Some(1.0),
        });
        controls.push(DialogControl::Number {
            id: "report_height_tolerance".to_string(),
            label: t("exp.pages.height_tolerance").to_string(),
            default: self.display.height_tolerance_m,
            min: Some(0.0),
            max: Some(1.0),
            step: Some(0.005),
        });
        controls.push(DialogControl::Number {
            id: "report_min_pipe_length".to_string(),
            label: t("exp.pages.min_pipe_length").to_string(),
            default: self.display.min_pipe_length_m,
            min: Some(0.0),
            max: None,
            step: Some(0.01),
        });
        controls
    }

    /// Options after the export dialog was submitted (missing values keep
    /// the current state).
    pub fn with_dialog_values(&self, values: &HashMap<String, DialogValue>) -> Self {
        let mut options = *self;
        if let Some(DialogValue::Number(page)) = values.get("report_results_start_page") {
            if page.is_finite() {
                options.set_results_start_page((*page).round().max(1.0) as u32);
            }
        }
        if let Some(DialogValue::Number(page)) = values.get("report_pipe_list_start_page") {
            if page.is_finite() {
                options.set_pipe_list_start_page((*page).round().max(1.0) as u32);
            }
        }
        for flag in 1..=PAGE_FLAG_COUNT {
            if let Some(DialogValue::Bool(enabled)) = values.get(&format!("report_page_{flag}")) {
                options.set_page_enabled(flag, *enabled);
            }
        }
        let mut display = options.display;
        if let Some(DialogValue::Number(value)) = values.get("report_flow_accuracy") {
            display.set_flow_accuracy_l_min(*value);
        }
        if let Some(DialogValue::Number(value)) = values.get("report_pressure_accuracy") {
            display.set_pressure_accuracy_bar(*value);
        }
        if let Some(DialogValue::Bool(value)) = values.get("report_hide_below_accuracy") {
            display.set_hides_below_accuracy(*value);
        }
        if let Some(DialogValue::Bool(value)) = values.get("report_always_positive") {
            display.set_prints_positively(*value);
        }
        if let Some(DialogValue::Bool(value)) = values.get("report_zero_as_space") {
            display.set_prints_zero_as_space(*value);
        }
        if let Some(DialogValue::Bool(value)) = values.get("report_supply_first") {
            display.set_supply_pipes_first(*value);
        }
        if let Some(DialogValue::Bool(value)) = values.get("report_flow_times") {
            display.set_shows_flow_times(*value);
        }
        if let Some(DialogValue::Bool(value)) = values.get("report_suppress_short") {
            display.set_suppresses_short_pipes(*value);
        }
        if let Some(DialogValue::Number(value)) = values.get("report_min_pipe_length") {
            display.set_min_pipe_length_m(*value);
        }
        if let Some(DialogValue::Number(value)) = values.get("report_k_decimals") {
            if value.is_finite() {
                display.set_k_decimals(value.max(0.0).round() as usize);
            }
        }
        let mut tints = display.percent_tints();
        for (slot, id) in tints.iter_mut().zip([
            "report_percent_flow",
            "report_percent_loss",
            "report_percent_velocity",
        ]) {
            if let Some(DialogValue::Bool(value)) = values.get(id) {
                *slot = *value;
            }
        }
        display.set_percent_tints(tints);
        if let Some(DialogValue::Number(value)) = values.get("report_height_tolerance") {
            display.set_height_tolerance_m(*value);
        }
        if let Some(DialogValue::Bool(value)) = values.get("report_compact_layout") {
            display.set_compact_layout(*value);
        }
        options.set_display(display);
        options
    }
}

/// One page of the printed report.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageKind {
    /// Cover sheet (`SpriKpf.FRP`): project data, addresses, result block.
    Cover,
    /// Pressure-loss table page (`SpiTab.FRP`), `first_row`/`rows` into the
    /// combined element table (pipes and sprinklers).
    Table {
        /// Index of the first element row on this page.
        first_row: usize,
        /// Number of element rows on this page (≤ 30).
        rows: usize,
    },
    /// Equivalent-length table (`AequiPag.FRP`).
    EquivalentLengths,
    /// Fitting list (`FormList.FRP`).
    Fittings,
    /// Pipe lengths (`Rohrlängen`, `Flag_9`).
    PipeLengths,
    /// Pipe list (`RohreList.FRP`).
    PipeList,
    /// Pump/supply diagram page.
    Diagram,
}

/// A page with its printed number.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlannedPage {
    /// Page type.
    pub kind: PageKind,
    /// Printed page number (start page + index).
    pub number: u32,
    /// Zero-based position in the plan (0 = first page).
    pub index: usize,
}

/// Build the printed page plan from the output flags.
///
/// `table_rows` is the number of element rows of the combined pressure-loss
/// table (pipes and sprinklers, one row per element).
pub fn page_plan(
    project: &Project,
    options: &ReportOptions,
    table_rows: usize,
) -> Vec<PlannedPage> {
    let mut kinds = Vec::new();
    if options.page_enabled(1) {
        kinds.push(PageKind::Cover);
    }
    if options.page_enabled(2) && table_rows > 0 {
        let mut first = 0usize;
        while first < table_rows {
            let rows = (table_rows - first).min(TABLE_ROWS_PER_PAGE);
            kinds.push(PageKind::Table {
                first_row: first,
                rows,
            });
            first += rows;
        }
    }
    if options.page_enabled(5) && !project.network.pipes.is_empty() {
        kinds.push(PageKind::EquivalentLengths);
    }
    if options.page_enabled(8) && !project.network.pipes.is_empty() {
        kinds.push(PageKind::Fittings);
    }
    if options.page_enabled(9) && !project.network.pipes.is_empty() {
        kinds.push(PageKind::PipeLengths);
    }
    if options.page_enabled(10) && !project.network.pipes.is_empty() {
        kinds.push(PageKind::PipeList);
    }
    if options.page_enabled(6) {
        kinds.push(PageKind::Diagram);
    }
    let mut result_number = options.results_start_page();
    let mut pipe_number = options.pipe_list_start_page();
    kinds
        .into_iter()
        .enumerate()
        .map(|(index, kind)| {
            // Pipe lists have their own user-controlled start page
            // (`StartRohrliste`), all other pages follow the results start.
            let number = if matches!(kind, PageKind::PipeList) {
                let number = pipe_number;
                pipe_number = pipe_number.saturating_add(1);
                number
            } else {
                let number = result_number;
                result_number = result_number.saturating_add(1);
                number
            };
            PlannedPage {
                kind,
                number,
                index,
            }
        })
        .collect()
}

/// Page header line of every printed page: title, project, drawing and
/// `Page n of m` (the table pages print `Page : n`).
#[cfg(test)]
pub fn page_header(project: &Project, drawing: &str, page: &PlannedPage, total: usize) -> String {
    let title = page_title(page.kind);
    let subject = if project.header.object_name.trim().is_empty() {
        project.header.project_number.clone()
    } else {
        project.header.object_name.clone()
    };
    crate::i18n::tf(
        "exp.pages.header",
        &[
            ("title", &title),
            ("project", &subject),
            ("drawing", &drawing),
            ("page", &page.number.to_string()),
            ("total", &total.to_string()),
        ],
    )
}

/// Human title of a planned page.
pub fn page_title(kind: PageKind) -> &'static str {
    match kind {
        PageKind::Cover => t("exp.pages.cover"),
        PageKind::Table { .. } => t("exp.pages.table"),
        PageKind::EquivalentLengths => t("exp.pages.equivalent"),
        PageKind::Fittings => t("exp.pages.fittings"),
        PageKind::PipeLengths => t("exp.pages.pipe_lengths"),
        PageKind::PipeList => t("exp.pages.pipe_lists"),
        PageKind::Diagram => t("exp.pages.diagram"),
    }
}

/// The four three-line header blocks, system checkboxes and calculated-for of the
/// cover sheet.
///
/// The typed [`ProjectHeader`](spri_model::ProjectHeader) fields are the only
/// source: installer `installer_*` (Errichter), operator `operator`/`street`/
/// `city` (Betreiber), project number `project_number*` (Projekt-Nr.) and
/// building `building_*` (Gebäude). The tick boxes print
/// `active_area_favourability`, `report_floor`/`report_area_number` carry the
/// rest and the calculated-for tick comes from the stored calculation mode (see
/// [`is_pump_pressure`]). Old records keep their single fields as line 1;
/// lines 2/3 default empty (`serde(default)`), so no load migration is needed.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CoverData {
    /// Installer (Errichter) address lines, empty lines included.
    pub installer: [String; 3],
    /// Client/operator (Betreiber) address lines, empty lines included.
    pub client: [String; 3],
    /// Project number (Projekt-Nr.) lines 1…3, empty lines included.
    pub project_number: [String; 3],
    /// Building (Gebäude) lines 1…3, empty lines included.
    pub building: [String; 3],
    /// Project manager text shown on the full layout's page.
    pub project_management: String,
    /// Clerk (Sachbearbeiter).
    pub clerk: String,
    /// Project date as stored.
    pub date: String,
    /// Object/site (Objekt).
    pub object: String,
    /// Storage type (Lagerart).
    pub storage_type: String,
    /// Storage/BG class.
    pub storage_class: String,
    /// System type (Nassanlage, Trockenanlage, …) **the run used** (the stored
    /// [`spri_model::RunSnapshot`] when results exist).
    pub system: crate::setup::SystemType,
    /// Dry system with a quick opener (`Trockenschnellanlage`): the run
    /// settings' `dry_accelerator` flag for [`SystemType::Dry`].
    pub dry_accelerator: bool,
    /// `BG` group exactly as stored in the project (`hazard_class`), printed
    /// verbatim on the cover.
    pub bg: String,
    /// Most favourable area selected (`günstigste`).
    pub favourable: bool,
    /// Most unfavourable area selected (`ungünstigste`).
    pub unfavourable: bool,
    /// calculated-for: design pressure at the sprinkler.
    pub pressure_at_sprinkler: bool,
    /// calculated-for: pump pressure.
    pub pump_pressure: bool,
    /// Hazen-Williams C value when set (`> 0`).
    pub c_value: Option<f64>,
    /// Pipe standard text.
    pub pipe_standard: String,
    /// Deluge-system description (`ProjectHeader::deluge_description`).
    pub deluge_description: String,
    /// Deluge-system size (`ProjectHeader::deluge_size`).
    pub deluge_size: String,
    /// Hydrant allowance, l/min.
    pub hydrant_flow_l_min: Option<f64>,
    /// Hydrant node number.
    pub hydrant_node: String,
    /// Riser/branch number (`Strangrohr-Nr.`).
    pub branch_no: String,
    /// Sprinkler number.
    pub sprinkler_no: String,
}

impl CoverData {
    /// Read the cover block from the project record.
    pub fn from_project(project: &Project) -> Self {
        // Names, addresses and dates are presentation and stay live (a typo
        // can be fixed without recalculating); everything the calculation
        // read comes from the run's header.
        let header = &project.header;
        let run = crate::features::dry::run_header(project);
        let system = crate::features::dry::summary(project).system;
        // Both come from the run settings (snapshot) for a stored run, so the
        // cover describes the calculation it belongs to.
        let dry_accelerator = crate::features::dry::run_settings(project).dry_accelerator;
        let pump_pressure = is_pump_pressure(project);
        let branch_no = run.hydrant_pipe_number.trim();
        let sprinkler_no = run.hydrant_sprinkler_number.trim();
        Self {
            installer: [
                header.installer_name.clone(),
                header.installer_street.clone(),
                header.installer_city.clone(),
            ],
            client: [
                header.operator.clone(),
                header.street.clone(),
                header.city.clone(),
            ],
            project_number: [
                header.project_number.clone(),
                header.project_number_line2.clone(),
                header.project_number_line3.clone(),
            ],
            building: [
                header.building_name.clone(),
                header.building_line2.clone(),
                header.building_line3.clone(),
            ],
            project_management: header.project_management.clone(),
            clerk: header.clerk.clone(),
            date: header.date.clone(),
            object: header.object_name.clone(),
            storage_type: run.storage_type.clone(),
            storage_class: run.storage_class.clone(),
            system,
            dry_accelerator,
            // Stored results describe their run.
            bg: run.hazard_class.clone(),
            // One source: the cover tick boxes print the run's area choice.
            favourable: run.active_area_favourability
                == spri_model::AreaFavourability::MostFavourable,
            unfavourable: run.active_area_favourability
                == spri_model::AreaFavourability::LeastFavourable,
            pressure_at_sprinkler: !pump_pressure,
            pump_pressure,
            c_value: {
                let c = crate::features::dry::run_c_value_default(project);
                (c > 0.0).then_some(c)
            },
            // The standard the run used, not the live header mirror
            // like the other run fields above.
            pipe_standard: run.pipe_standard.clone(),
            deluge_description: header.deluge_description.clone(),
            deluge_size: header.deluge_size.clone(),
            hydrant_flow_l_min: (run.hydrant_water_l_min > 0.0).then_some(run.hydrant_water_l_min),
            hydrant_node: hydrant_node(project),
            branch_no: if branch_no.is_empty() {
                "0".to_string()
            } else {
                branch_no.to_string()
            },
            sprinkler_no: if sprinkler_no.is_empty() {
                "0".to_string()
            } else {
                sprinkler_no.to_string()
            },
        }
    }
}

/// Node number of the hydrant the cover names.
///
/// Derived from the model: the hydrant emitter's node, else — when the project
/// carries a hydrant allowance — the supply node. There is no separate stored
/// cover key; the legacy `ocs.report.hydrant_node` was never written.
fn hydrant_node(project: &Project) -> String {
    let node = project
        .network
        .emitters
        .values()
        .find(|emitter| emitter.kind == spri_model::EmitterKind::Hydrant)
        .map(|emitter| emitter.node)
        .or_else(|| {
            (crate::features::dry::run_header(project).hydrant_water_l_min > 0.0)
                .then(|| {
                    project
                        .network
                        .supplies
                        .values()
                        .next()
                        .map(|supply| supply.node)
                })
                .flatten()
        });
    node.and_then(|id| project.network.nodes.get(&id))
        .map(|node| {
            if node.number.trim().is_empty() {
                node.label.clone()
            } else {
                node.number.clone()
            }
        })
        .unwrap_or_default()
}

/// Active calculated-for choice of a project: `true` = `Pumpendruck`
/// (`Arbeitsweise == 1`, pressure at the feed point).
///
/// One source for the cover, the PDF/XLSX summary and the results window: the
/// tick **is** the stored calculation mode, never a second cover field or the
/// supply kind. `CalculationMode::Prescribed`
/// solves at the given supply (mode 1 → `Pumpendruck`); `WorstSprinkler`
/// prescribes the worst sprinkler (mode 3 → pressure at sprinkler/hydrant/
/// nozzle).
pub fn is_pump_pressure(project: &Project) -> bool {
    crate::features::dry::run_calculation_mode(project)
        != crate::setup::dialog::CalculationMode::WorstSprinkler
}

/// Label of the calculated-for checkbox.
///
/// `pump = true` is always `Pumpendruck`; the sprinkler-side label depends on
/// the system type: a hydrant system prints `Druck am Hydrant`, a deluge/nozzle
/// system `Druck an Düse`, everything else `Druck am Sprinkler`.
pub fn vorgabe_label(project: &Project, pump: bool) -> &'static str {
    if pump {
        return t("exp.cover.pump_pressure");
    }
    let system = crate::features::dry::summary(project).system;
    // Branch order: hydrant (Anlagenart 6) before deluge
    // (Anlagenart 5), both after the `Pumpendruck` override above.
    if system == crate::setup::SystemType::Hydrant
        || project
            .network
            .emitters
            .values()
            .any(|emitter| emitter.kind == spri_model::EmitterKind::Hydrant)
        || crate::features::dry::run_header(project).hydrant_water_l_min > 0.0
    {
        return t("exp.cover.pressure_at_hydrant");
    }
    if matches!(
        system,
        crate::setup::SystemType::Deluge | crate::setup::SystemType::Foam
    ) || project
        .network
        .emitters
        .values()
        .any(|emitter| emitter.kind == spri_model::EmitterKind::Nozzle)
    {
        return t("exp.cover.pressure_at_nozzle");
    }
    t("exp.cover.pressure_at_sprinkler")
}

/// Checkbox glyph used by the cover and calculated-for (`☒` ticked, `☐` empty).
///
pub fn checkbox(checked: bool) -> &'static str {
    if checked {
        "☒"
    } else {
        "☐"
    }
}

/// Labels printed on the pump diagram page (C3).
///
/// Every numeric value comes from the shared [`SupplyDiagram`] built by
/// [`crate::calc::export::supply_figures`]; this struct only labels them.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct DiagramLabels {
    /// Pump type (catalog reference or free label; empty without a pump).
    pub pump_type: String,
    /// Approval or listing of the catalog entry as the manufacturer publishes it
    /// (e.g. a VdS number, an EN standard, FM); empty when absent.
    pub approval: String,
    /// Floor (Geschoss) from the project record; empty when absent.
    pub floor: String,
    /// Design-area number (`Nr. der Wirkfläche`).
    pub area_no: String,
    /// Required design flow `Q hydr`, l/min.
    pub q_hydr: Option<f64>,
    /// Required design pressure `P hydr`, bar.
    pub p_hydr: Option<f64>,
    /// Operating-point flow `Q nenn`, l/min; `None` on `n.OK`.
    pub q_nenn: Option<f64>,
    /// Operating-point pressure `P nenn`, bar; `None` on `n.OK`.
    pub p_nenn: Option<f64>,
    /// Pressure reserve `P nenn − P hydr`, bar; `None` on `n.OK`.
    pub pressure_reserve: Option<f64>,
    /// Flow reserve `Q nenn − Q hydr`, l/min; `None` on `n.OK`.
    pub flow_reserve: Option<f64>,
    /// Flow exponent of the demand line (`Teilung = Q^exp`).
    pub exponent: f64,
    /// Supply verdict `n.OK` (no intersection with the pump curve).
    pub no_intersection: bool,
}

/// One row of the diagram label table: label, value, unit (the unit is empty
/// for text rows and for `n.OK`).
#[derive(Debug, Clone, PartialEq)]
pub struct DiagramRow {
    pub label: String,
    pub value: String,
    pub unit: String,
}

impl DiagramLabels {
    /// Build the diagram labels of a solved project.
    pub fn from_project(project: &Project, meta: &super::export::ReportMeta) -> Self {
        let diagram = meta.diagram.as_ref();
        let pump = project.network.pumps.values().next();
        let pump_type = pump
            .map(|pump| {
                if !pump.label.trim().is_empty() {
                    pump.label.clone()
                } else if let Some(reference) = pump.catalog_ref.as_deref() {
                    reference.to_string()
                } else {
                    pump.number.clone()
                }
            })
            .unwrap_or_default();
        let approval = pump
            .and_then(|pump| pump.catalog_ref.as_deref())
            .and_then(pump_approval)
            .unwrap_or_default();
        let floor = project.header.report_floor.clone();
        // The area the stored results belong to.
        let area_no = crate::features::dry::area_of_results_number(project)
            .or_else(|| {
                Some(project.header.report_area_number.clone())
                    .filter(|number| !number.trim().is_empty())
            })
            .unwrap_or_else(|| "0".to_string());
        let (q_hydr, p_hydr) = diagram
            .and_then(|diagram| diagram.design)
            .map(|(flow, pressure)| (Some(flow), Some(pressure)))
            .unwrap_or((None, None));
        let no_intersection = diagram.is_some_and(|diagram| diagram.verdict.is_no_intersection());
        Self {
            pump_type,
            approval,
            floor,
            area_no,
            q_hydr,
            p_hydr,
            q_nenn: diagram
                .filter(|_| !no_intersection)
                .map(|diagram| diagram.operating.0),
            p_nenn: diagram
                .filter(|_| !no_intersection)
                .map(|diagram| diagram.operating.1),
            pressure_reserve: diagram
                .filter(|_| !no_intersection)
                .and_then(|diagram| diagram.pressure_reserve_bar()),
            flow_reserve: diagram
                .filter(|_| !no_intersection)
                .and_then(|diagram| diagram.flow_reserve_l_min()),
            exponent: diagram.map_or(1.85, |diagram| diagram.exponent),
            no_intersection,
        }
    }

    /// `n.OK` for a missing operating-point figure, else empty.
    fn missing(&self) -> String {
        if self.no_intersection {
            t("exp.n_ok").to_string()
        } else {
            String::new()
        }
    }

    /// The label table of the diagram page, one source for every output:
    /// Pump type, approval, floor, area number, then
    /// `Q/P hydr` and `Q/P nenn` (`n.OK` without an operating point).
    pub fn rows(&self, units: crate::units::Units) -> Vec<DiagramRow> {
        use crate::units::Quantity;
        let mut rows: Vec<DiagramRow> = [
            (t("exp.diagram.pump_type"), &self.pump_type),
            (t("exp.diagram.approval"), &self.approval),
            (t("exp.diagram.floor"), &self.floor),
            (t("exp.diagram.area_no"), &self.area_no),
        ]
        .into_iter()
        .map(|(label, value)| DiagramRow {
            label: label.to_string(),
            value: value.clone(),
            unit: String::new(),
        })
        .collect();
        for (label, value, quantity, decimals) in [
            (t("exp.diagram.q_hydr"), self.q_hydr, Quantity::Flow, 1),
            (t("exp.diagram.p_hydr"), self.p_hydr, Quantity::Pressure, 3),
            (t("exp.diagram.q_nenn"), self.q_nenn, Quantity::Flow, 1),
            (t("exp.diagram.p_nenn"), self.p_nenn, Quantity::Pressure, 3),
        ] {
            rows.push(match value {
                None if self.no_intersection => DiagramRow {
                    label: label.to_string(),
                    value: self.missing(),
                    unit: String::new(),
                },
                value => DiagramRow {
                    label: label.to_string(),
                    value: value
                        .map(|value| units.format_value(quantity, value, decimals))
                        .unwrap_or_default(),
                    unit: units.unit(quantity).to_string(),
                },
            });
        }
        rows
    }

    /// The diagram footer: `P hydr`, `Q hydr`,
    /// `P nominal`, `Q nominal`, `P reserve`, `Q reserve`, each with its unit
    /// (`n.OK` / `–` when absent).
    pub fn footer(&self, units: crate::units::Units) -> [(&'static str, String); 6] {
        use crate::units::Quantity;
        let operating = |value: Option<f64>, quantity, decimals| {
            value
                .map(|value| units.format(quantity, value, decimals))
                .unwrap_or_else(|| {
                    Some(self.missing())
                        .filter(|text| !text.is_empty())
                        .unwrap_or_else(|| "–".to_string())
                })
        };
        let design = |value: Option<f64>, quantity, decimals| {
            value
                .map(|value| units.format(quantity, value, decimals))
                .unwrap_or_else(|| "–".to_string())
        };
        [
            ("P demand", design(self.p_hydr, Quantity::Pressure, 3)),
            ("Q demand", design(self.q_hydr, Quantity::Flow, 1)),
            ("P nominal", operating(self.p_nenn, Quantity::Pressure, 3)),
            ("Q nominal", operating(self.q_nenn, Quantity::Flow, 1)),
            (
                "P reserve",
                operating(self.pressure_reserve, Quantity::Pressure, 3),
            ),
            ("Q reserve", operating(self.flow_reserve, Quantity::Flow, 1)),
        ]
    }
}

/// Approval number of the pump catalog entry referenced by `catalog_ref`.
fn pump_approval(reference: &str) -> Option<String> {
    let id = reference.trim().parse::<u32>().ok()?;
    let catalog = crate::features::pump_catalog::load_user_catalog();
    catalog
        .get(id)
        .map(|entry| entry.approval.trim().to_string())
        .filter(|approval| !approval.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use spri_model::{DesignArea, DesignAreaId, NodeId, Pipe, PipeId, PipeRole};

    /// Store the plugin settings that carry the calculation mode.
    fn set_calculation_mode(project: &mut Project, mode: crate::setup::dialog::CalculationMode) {
        let settings = crate::setup::PluginSettings {
            calculation_mode: mode,
            ..Default::default()
        };
        project.legacy.insert(
            crate::setup::SETTINGS_KEY.to_string(),
            serde_json::to_value(settings).expect("settings"),
        );
    }

    fn project_with_pipes(count: usize) -> Project {
        let mut project = Project::new();
        let from = NodeId::new();
        let to = NodeId::new();
        project
            .network
            .insert_node(spri_model::Node::new(from, "1"));
        project.network.insert_node(spri_model::Node::new(to, "2"));
        for index in 0..count {
            let mut pipe = Pipe::new(
                PipeId::new(),
                format!("V 1-{index}"),
                from,
                to,
                PipeRole::Strangrohr,
            );
            pipe.nominal_dn = 50;
            project.network.insert_pipe(pipe);
        }
        project
    }

    #[test]
    fn default_options_are_the_shipped_page_set_and_start_at_page_one() {
        let options = ReportOptions::from_project(&Project::new());
        assert_eq!(options.results_start_page(), 1);
        assert_eq!(options.pipe_list_start_page(), 1);
        for (flag, expected) in DEFAULT_PAGE_FLAGS.iter().enumerate() {
            assert_eq!(options.page_enabled(flag + 1), *expected);
        }
        assert!(!options.page_enabled(3) && options.page_enabled(5));
    }

    #[test]
    fn options_round_trip_through_the_project_record() {
        let mut project = Project::new();
        let mut options = ReportOptions::default();
        options.set_results_start_page(7);
        options.set_pipe_list_start_page(9);
        options.set_page_enabled(3, true);
        options.set_page_enabled(10, false);
        let mut display = options.display();
        display.set_flow_accuracy_l_min(0.2);
        display.set_pressure_accuracy_bar(0.002);
        display.set_hides_below_accuracy(true);
        display.set_prints_positively(true);
        display.set_prints_zero_as_space(false);
        options.set_display(display);
        options.store_in_project(&mut project);
        // Typed header fields are the only source; the legacy key is gone.
        assert_eq!(project.header.results_start_page, 7);
        assert_eq!(project.header.pipe_list_start_page, 9);
        assert!(!project.legacy.contains_key("ocs.report.start_page"));
        let read = ReportOptions::from_project(&project);
        assert_eq!(read, options);
        assert_eq!(read.results_start_page(), 7);
        assert_eq!(read.pipe_list_start_page(), 9);
        assert!(read.page_enabled(3) && !read.page_enabled(10));
        assert_eq!(read.display(), display);
    }

    #[test]
    fn display_uses_imported_defaults_and_the_documented_rules() {
        // "System Data": accuracy 0.100 l/min / 0.001 bar,
        // "hide below" off, "always positive" off, "0.0 as space" on.
        let display = ReportDisplay::default();
        let units = Units::Metric;
        // A noise-level flow is the value 0 within the accuracy → blank.
        assert_eq!(display.format_value(units, Quantity::Flow, 1e-9, 1), "");
        assert_eq!(display.format_value(units, Quantity::Flow, 0.05, 1), "");
        // 0.2 l/min survives, printed with one decimal.
        assert_eq!(display.format_value(units, Quantity::Flow, 0.2, 1), "0.2");
        // A real reverse flow keeps its sign (golden `-0,0000` is a real
        // -11 l/min pipe, so no sign suppression by default).
        assert_eq!(
            display.format_value(units, Quantity::Flow, -11.0, 1),
            "-11.0"
        );
        // Pressure below 0.001 bar is zero → blank.
        assert_eq!(
            display.format_value(units, Quantity::Pressure, 0.0004, 4),
            ""
        );

        // Hide-below prints nothing; always-positive drops the sign.
        let mut hidden = display;
        hidden.set_hides_below_accuracy(true);
        assert_eq!(hidden.format_value(units, Quantity::Flow, 0.05, 1), "");
        let mut positive = display;
        positive.set_prints_positively(true);
        assert_eq!(
            positive.format_value(units, Quantity::Flow, -11.0, 1),
            "11.0"
        );
        // Zero-as-space off prints the zero with its decimals.
        let mut keep_zero = display;
        keep_zero.set_prints_zero_as_space(false);
        assert_eq!(keep_zero.format_value(units, Quantity::Flow, 0.0, 1), "0.0");
        // Other quantities have no accuracy threshold (a velocity of 0.005
        // m/s prints; only an exact zero becomes a blank).
        assert_eq!(
            display.format_value(units, Quantity::Velocity, 0.005, 2),
            "0.01"
        );
        assert_eq!(display.format_value(units, Quantity::Velocity, 0.0, 2), "");
    }

    #[test]
    fn display_controls_sit_next_to_the_page_flags() {
        let options = ReportOptions::default();
        let controls = options.dialog_controls();
        let ids: Vec<String> = controls
            .iter()
            .filter_map(|control| match control {
                DialogControl::Number { id, .. } | DialogControl::Checkbox { id, .. } => {
                    Some(id.clone())
                }
                _ => None,
            })
            .collect();
        for id in [
            "report_flow_accuracy",
            "report_pressure_accuracy",
            "report_hide_below_accuracy",
            "report_always_positive",
            "report_zero_as_space",
        ] {
            assert!(ids.iter().any(|value| value == id), "missing {id}");
        }
        let mut values = HashMap::new();
        values.insert(
            "report_flow_accuracy".to_string(),
            DialogValue::Number(0.25),
        );
        values.insert("report_zero_as_space".to_string(), DialogValue::Bool(false));
        let read = options.with_dialog_values(&values);
        assert_eq!(
            read.display()
                .format_value(Units::Metric, Quantity::Flow, 0.0, 1),
            "0.0"
        );
        // The raised threshold turns 0.2 l/min into zero, which now prints
        // (zero-as-space is off); 0.3 l/min is above it.
        assert_eq!(
            read.display()
                .format_value(Units::Metric, Quantity::Flow, 0.2, 1),
            "0.0"
        );
        assert_eq!(
            read.display()
                .format_value(Units::Metric, Quantity::Flow, 0.3, 1),
            "0.3"
        );
    }

    #[test]
    fn ninety_four_rows_make_one_cover_four_table_pages_and_a_diagram() {
        let project = project_with_pipes(94);
        let plan = page_plan(&project, &ReportOptions::default(), 94);
        let kinds: Vec<PageKind> = plan.iter().map(|page| page.kind).collect();
        assert_eq!(kinds[0], PageKind::Cover);
        assert_eq!(
            &kinds[1..5],
            &[
                PageKind::Table {
                    first_row: 0,
                    rows: 30
                },
                PageKind::Table {
                    first_row: 30,
                    rows: 30
                },
                PageKind::Table {
                    first_row: 60,
                    rows: 30
                },
                PageKind::Table {
                    first_row: 90,
                    rows: 4
                },
            ]
        );
        assert_eq!(kinds.last(), Some(&PageKind::Diagram));
        assert_eq!(
            plan.len(),
            10,
            "cover + 4 table + 4 optional pages + diagram"
        );
    }

    #[test]
    fn project_page_map_is_cover_four_table_pages_and_a_diagram() {
        // Example: 94 element rows over 4 table pages
        // (30/30/30/4), optional older pages off -> 6 printed pages.
        let project = project_with_pipes(94);
        let mut options = ReportOptions::default();
        options.set_page_enabled(5, false);
        options.set_page_enabled(8, false);
        options.set_page_enabled(9, false);
        options.set_page_enabled(10, false);
        let plan = page_plan(&project, &options, 94);
        assert_eq!(plan.len(), 6);
        assert_eq!(
            plan.iter()
                .filter(|page| matches!(page.kind, PageKind::Table { .. }))
                .count(),
            4
        );
        assert_eq!(plan.last().map(|page| page.kind), Some(PageKind::Diagram));
    }

    #[test]
    fn start_pages_shift_results_and_pipe_list_independently() {
        let project = project_with_pipes(31);
        let mut options = ReportOptions::default();
        options.set_results_start_page(5);
        options.set_pipe_list_start_page(20);
        let plan = page_plan(&project, &options, 31);
        let numbers: Vec<u32> = plan.iter().map(|page| page.number).collect();
        assert_eq!(&numbers[..4], &[5, 6, 7, 8]);
        let pipe_list = plan
            .iter()
            .find(|page| page.kind == PageKind::PipeList)
            .expect("pipe list page");
        assert_eq!(pipe_list.number, 20);
        let diagram = plan
            .iter()
            .find(|page| page.kind == PageKind::Diagram)
            .expect("diagram page");
        // The pipe list has its own start page; the results sequence continues.
        assert_eq!(diagram.number, 11);
    }

    #[test]
    fn legacy_start_page_is_read_once_and_migrated_to_the_typed_fields() {
        let mut project = Project::new();
        project
            .legacy
            .insert("ocs.report.start_page".to_string(), json!(6));
        let options = ReportOptions::from_project(&project);
        assert_eq!(options.results_start_page(), 6);
        assert_eq!(options.pipe_list_start_page(), 6);
        options.store_in_project(&mut project);
        assert_eq!(project.header.results_start_page, 6);
        assert_eq!(project.header.pipe_list_start_page, 6);
        assert!(!project.legacy.contains_key("ocs.report.start_page"));
    }

    #[test]
    fn page_header_names_project_drawing_and_page_of_total() {
        let mut project = Project::new();
        project.header.object_name = "Demo project".to_string();
        let plan = page_plan(&project, &ReportOptions::default(), 0);
        let header = page_header(&project, "demo.dwg", &plan[0], plan.len());
        assert!(header.contains("Demo project"), "{header}");
        assert!(header.contains("demo.dwg"), "{header}");
        assert!(header.contains("Page 1 of 2"), "{header}");
    }

    #[test]
    fn cover_reads_both_address_blocks_and_vorgaben_from_the_typed_header() {
        let mut project = Project::new();
        project.header.operator = "Example Client GmbH".to_string();
        project.header.street = "Client Street 2".to_string();
        project.header.city = "11111 Client City".to_string();
        project.header.installer_name = "Example Installer Ltd".to_string();
        project.header.installer_street = "Installer Street 1".to_string();
        project.header.installer_city = "22222 Installer City".to_string();
        project.header.building_name = "Example Building".to_string();
        project.header.building_line2 = "Level 2".to_string();
        project.header.project_number = "P-EXAMPLE".to_string();
        project.header.project_number_line3 = "Part 3".to_string();
        project.header.project_management = "Project manager".to_string();
        set_calculation_mode(
            &mut project,
            crate::setup::dialog::CalculationMode::Prescribed,
        );
        project.header.active_area_favourability = spri_model::AreaFavourability::MostFavourable;
        project.header.hydrant_water_l_min = 400.0;
        project.header.hydrant_pipe_number = "R1".to_string();
        project.header.hydrant_sprinkler_number = "S7".to_string();
        let cover = CoverData::from_project(&project);
        assert_eq!(cover.installer[0], "Example Installer Ltd");
        assert_eq!(cover.client[0], "Example Client GmbH");
        assert_eq!(cover.building, ["Example Building", "Level 2", ""]);
        assert_eq!(cover.project_number, ["P-EXAMPLE", "", "Part 3"]);
        assert_eq!(cover.project_management, "Project manager");
        assert!(cover.pump_pressure && !cover.pressure_at_sprinkler);
        assert!(cover.favourable && !cover.unfavourable);
        assert_eq!(cover.hydrant_flow_l_min, Some(400.0));
        assert_eq!(cover.branch_no, "R1");
        assert_eq!(cover.sprinkler_no, "S7");
        assert_eq!(checkbox(true), "☒");
        assert_eq!(checkbox(false), "☐");
    }

    #[test]
    fn cover_pipe_standard_comes_from_the_run_snapshot() {
        // The cover names the pipe standard the stored run
        // used, not the live header mirror.
        let mut project = Project::new();
        project.header.pipe_standard = "DIN 2448/2458 (live)".to_string();
        project.results = Some(spri_model::Results {
            run: Some(spri_model::RunSnapshot {
                header: Some(spri_model::ProjectHeader {
                    pipe_standard: "DIN EN 10255 (run)".to_string(),
                    ..project.header.clone()
                }),
                ..spri_model::RunSnapshot::default()
            }),
            ..spri_model::Results::default()
        });
        assert_eq!(
            CoverData::from_project(&project).pipe_standard,
            "DIN EN 10255 (run)"
        );
    }

    #[test]
    fn cover_hydrant_node_comes_from_the_hydrant_emitter() {
        // The cover derives the node from the model; the
        // never-written legacy key is not a second source.
        let mut project = Project::new();
        let node = NodeId::new();
        project
            .network
            .insert_node(spri_model::Node::new(node, "N7"));
        project.network.insert_emitter(spri_model::Emitter::new(
            spri_model::EmitterId::new(),
            "H1",
            spri_model::EmitterKind::Hydrant,
            node,
        ));
        project.legacy.insert(
            "ocs.report.hydrant_node".to_string(),
            serde_json::json!("STALE"),
        );
        assert_eq!(CoverData::from_project(&project).hydrant_node, "N7");

        // Without a hydrant emitter the allowance names the supply node.
        let mut project = Project::new();
        let supply_node = NodeId::new();
        project
            .network
            .insert_node(spri_model::Node::new(supply_node, "E0"));
        project.network.insert_supply(spri_model::Supply::new(
            spri_model::SupplyId::new(),
            "E0",
            supply_node,
        ));
        project.header.hydrant_water_l_min = 400.0;
        assert_eq!(CoverData::from_project(&project).hydrant_node, "E0");
    }

    #[test]
    fn hydrant_pipe_and_sprinkler_numbers_feed_the_report_filters() {
        // The project dialog's pipe and
        // sprinkler numbers are the report's `StrangNr` / `SprinkNr` filters;
        // they define no further hydraulic role.
        let mut project = Project::new();
        let default = CoverData::from_project(&project);
        assert_eq!(
            (default.branch_no.as_str(), default.sprinkler_no.as_str()),
            ("0", "0")
        );

        project.header.hydrant_pipe_number = "R21".to_string();
        project.header.hydrant_sprinkler_number = "S4".to_string();
        let cover = CoverData::from_project(&project);
        assert_eq!(cover.branch_no, "R21");
        assert_eq!(cover.sprinkler_no, "S4");
    }

    #[test]
    fn cover_checkbox_defaults_match_the_shipped_form() {
        let mut project = Project::new();
        set_calculation_mode(
            &mut project,
            crate::setup::dialog::CalculationMode::Prescribed,
        );
        let cover = CoverData::from_project(&project);
        assert!(!cover.favourable, "most favourable is not ticked");
        assert!(
            cover.unfavourable,
            "most unfavourable is ticked by default (DIALOGS_DCL §2.14)"
        );
        // Default calculation mode is `Prescribed` (Arbeitsweise 1): the
        // `Pumpendruck` box is ticked, not the sprinkler box.
        assert!(cover.pump_pressure && !cover.pressure_at_sprinkler);
        assert_eq!(cover.branch_no, "0");
        assert_eq!(cover.sprinkler_no, "0");
    }

    #[test]
    fn fixed_pressure_supply_with_sprinkler_mode_ticks_the_sprinkler_box() {
        use spri_model::{Node, Supply, SupplyId, SupplyKind};
        let mut project = Project::new();
        let node = NodeId::new();
        project.network.insert_node(Node::new(node, "E0"));
        let mut supply = Supply::new(SupplyId::new(), "E0", node);
        supply.kind = SupplyKind::FixedPressure(spri_model::Pressure::from_bar(6.0));
        project.network.insert_supply(supply);
        // The mode, not the (fixed-pressure) supply kind, decides the tick.
        set_calculation_mode(
            &mut project,
            crate::setup::dialog::CalculationMode::WorstSprinkler,
        );
        let cover = CoverData::from_project(&project);
        assert!(cover.pressure_at_sprinkler && !cover.pump_pressure);
        assert!(!is_pump_pressure(&project));
        assert_eq!(
            vorgabe_label(&project, false),
            t("exp.cover.pressure_at_sprinkler")
        );
        assert_eq!(vorgabe_label(&project, true), t("exp.cover.pump_pressure"));
    }

    #[test]
    fn vorgabe_label_uses_hydrant_and_nozzle_names() {
        use spri_model::{Emitter, EmitterId, EmitterKind, Node, NodeId};
        let mut project = Project::new();
        let node = NodeId::new();
        project.network.insert_node(Node::new(node, "N1"));
        let hydrant = Emitter::new(EmitterId::new(), "H1", EmitterKind::Hydrant, node);
        project.network.insert_emitter(hydrant);
        assert_eq!(
            vorgabe_label(&project, false),
            t("exp.cover.pressure_at_hydrant")
        );

        let mut nozzle_project = Project::new();
        nozzle_project.network.insert_node(Node::new(node, "N1"));
        let nozzle = Emitter::new(EmitterId::new(), "D1", EmitterKind::Nozzle, node);
        nozzle_project.network.insert_emitter(nozzle);
        assert_eq!(
            vorgabe_label(&nozzle_project, false),
            t("exp.cover.pressure_at_nozzle")
        );
    }

    #[test]
    fn diagram_labels_take_every_figure_from_the_shared_diagram() {
        let mut project = Project::new();
        let mut pump = spri_model::Pump::new(spri_model::PumpId::new(), "P1");
        pump.label = "Demo pump".to_string();
        project.network.insert_pump(pump);
        project
            .design_areas
            .push(DesignArea::new(DesignAreaId::new(), "0", 5.0, 180.0));
        let meta = super::super::export::ReportMeta {
            diagram: Some(super::super::export::SupplyDiagram {
                available: vec![(0.0, 10.0), (6000.0, 8.0)],
                design: Some((5269.5, 9.593)),
                operating: (5461.3, 10.185),
                exponent: 1.85,
                verdict: super::super::export::SupplyVerdict::Ok,
                design_error: None,
            }),
            ..Default::default()
        };
        let labels = DiagramLabels::from_project(&project, &meta);
        assert_eq!(labels.pump_type, "Demo pump");
        assert_eq!(labels.area_no, "0");
        assert_eq!(labels.q_hydr, Some(5269.5));
        assert_eq!(labels.p_hydr, Some(9.593));
        assert_eq!(labels.q_nenn, Some(5461.3));
        assert_eq!(labels.p_nenn, Some(10.185));
        assert_eq!(labels.exponent, 1.85);
        assert!(!labels.no_intersection);
    }
}
