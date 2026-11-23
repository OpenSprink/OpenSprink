//! Undo/redo of plugin edits.
//!
//! The headless host keeps a real undo stack (`examples/support/mod.rs`):
//! `push_undo`/`begin_undo_group` snapshot the whole drawing (entities with
//! XDATA, the XRecord store with the element records and the project record,
//! tables, handle counter), `undo`/`redo` swap it, `end_undo_group` commits,
//! a scope-less mutation opens its own scope and a scope that changed nothing
//! is dropped — the semantics of `ocs-fork/src/app/plugin_host.rs`
//! (`push_undo`, `begin_undo_group`, `end_undo_group`,
//! `ensure_xrecord_undo_scope`) and `ocs-fork/src/app/history.rs`
//! (`push_undo_snapshot`, `finish_pending_history`, `undo_steps`).
//!
//! A test therefore edits a value through the plugin's own command/dialog, lets
//! the calculation read it, calls `undo` and lets the calculation read it
//! again: if any copy (stamp, element record, stored model, results) did not
//! travel with the others, the second run sees the old value and the test
//! fails. `redo` then has to bring every copy back to the edited value.
//!
//! Run: `cargo test -p spri-ocs --test consistency_undo`

#![forbid(unsafe_code)]

#[path = "../examples/support/mod.rs"]
mod support;

use std::collections::HashMap;

use ocs_plugin_api::dialog::{DialogResponse, DialogValue};
use ocs_plugin_api::host::{BuiltinPlugin, CommandStep, EntityType, Handle};
use spri_ocs::persist::{self, EntityStamp};
use spri_ocs::setup::{self, Standard};

/// `Project::legacy` key of the stored-results out-of-date flag
/// (`calc::STALE_KEY`, crate-private).
const STALE_KEY: &str = "calc.results_stale";

// Record row names (`persist::record` is crate-private; the names are the
// class parameters spelled out, like the other consistency tests).
const PIPE_DN: &str = "DN (mm)";
const SPRINKLER_COVERAGE: &str = "Coverage area (m2)";
const SPRINKLER_PRESSURE: &str = "Pressure (bar)";

fn run(host: &mut support::HeadlessHost, command: &str) -> bool {
    spri_ocs::SpriPlugin::new().dispatch(host, command)
}

fn calc(host: &mut support::HeadlessHost) {
    assert!(run(host, "SPRI_CALC"), "SPRI_CALC handled");
    let errors = host.take_errors();
    assert!(errors.is_empty(), "SPRI_CALC must not error: {errors:?}");
}

fn project(host: &support::HeadlessHost) -> spri_model::Project {
    persist::load_project(host)
        .expect("read project")
        .expect("project record")
}

/// Run a started edit dialog with `values` and dispatch the apply command it
/// returns (what the host does when the user presses OK).
fn submit_dialog(host: &mut support::HeadlessHost, values: &[(&str, DialogValue)]) {
    let mut command = host
        .interactive
        .take()
        .expect("the command opened a dialog");
    assert!(
        command.modal_dialog().is_some(),
        "the command shows a dialog"
    );
    let values: HashMap<String, DialogValue> = values
        .iter()
        .map(|(id, value)| ((*id).to_string(), value.clone()))
        .collect();
    let apply = match command.on_dialog_response(DialogResponse::Submitted(values)) {
        CommandStep::Dispatch(payload) => payload,
        other => panic!("the dialog must dispatch an apply command, got {other:?}"),
    };
    assert!(run(host, &apply), "apply {apply:?}");
    let errors = host.take_errors();
    assert!(errors.is_empty(), "{apply} must not error: {errors:?}");
}

fn number(value: f64) -> DialogValue {
    DialogValue::Number(value)
}

fn stamped_handles(
    host: &mut support::HeadlessHost,
    wanted: impl Fn(&EntityStamp) -> bool,
) -> Vec<(Handle, EntityStamp)> {
    persist::find_stamped_entities(host)
        .expect("find stamps")
        .into_iter()
        .filter(|item| wanted(&item.stamp))
        .map(|item| (item.handle, item.stamp))
        .collect()
}

fn pipe_stamp(host: &mut support::HeadlessHost, handle: Handle) -> persist::PipeStamp {
    match persist::read_stamp(host, handle) {
        Ok(Some(EntityStamp::Pipe(stamp))) => stamp,
        other => panic!("expected a pipe stamp on {handle}: {other:?}"),
    }
}

/// A pipe stamp that the gather turns into a model pipe of the same id and
/// whose solved flow is non-zero (a split LINE's first id is not in the model).
fn pipe_with_dn_and_flow(
    host: &mut support::HeadlessHost,
    dn: i32,
) -> (Handle, spri_model::PipeId) {
    let project = project(host);
    let results = project.results.as_ref().expect("results");
    stamped_handles(
        host,
        |stamp| matches!(stamp, EntityStamp::Pipe(pipe) if pipe.nominal_dn_mm == Some(dn)),
    )
    .into_iter()
    .find_map(|(handle, stamp)| {
        let EntityStamp::Pipe(pipe) = stamp else {
            return None;
        };
        let solved = results.pipe.get(&pipe.id)?;
        (project.network.pipes.contains_key(&pipe.id) && solved.flow.l_min() > 0.0)
            .then_some((handle, pipe.id))
    })
    .unwrap_or_else(|| panic!("a DN {dn} pipe with a solved flow"))
}

/// Display entities the result overlay regenerates (`TEXT`/`MTEXT` labels).
fn display_texts(host: &support::HeadlessHost) -> usize {
    host.doc
        .entities()
        .filter(|entity| matches!(entity, EntityType::Text(_) | EntityType::MText(_)))
        .count()
}

/// Which undo steps a single command produced, as its label list (tail only).
fn labels_after(host: &support::HeadlessHost, mark: usize) -> Vec<String> {
    host.undo_labels()
        .iter()
        .skip(mark)
        .map(|label| (*label).to_string())
        .collect()
}

// ---------------------------------------------------------------------------
// Undo case a — a pipe DN/series edit survives undo and redo in every copy
// ---------------------------------------------------------------------------

/// One dialog edit of a branch pipe (DN 25 → 50) changes the stamp, the
/// Properties record, the stored model (DN and resolved bore) and the solved
/// results. `undo` has to put **all** of them back to the pre-edit state, and a
/// second `SPRI_CALC` must not resurrect the edit from a session copy; `redo`
/// has to re-apply the whole set.
#[test]
fn undo_and_redo_restore_a_pipe_dn_edit_in_every_copy() {
    let mut host = support::build_tree().expect("tree demo");
    calc(&mut host);

    let handle = pipe_with_dn_and_flow(&mut host, 25).0;
    let id = pipe_stamp(&mut host, handle).id;
    let before = {
        let project = project(&host);
        let pipe = project.network.pipes.get(&id).expect("model pipe").clone();
        let results = project.results.as_ref().expect("results");
        (
            project.header.design_density_mm_min,
            pipe.nominal_dn,
            pipe.material.clone(),
            pipe.inner_diameter.mm(),
            results.pipe.get(&id).expect("pipe result").flow.l_min(),
        )
    };
    let before_record_dn = persist::read_element_record(&host, id.as_uuid())
        .expect("read record")
        .expect("pipe record")
        .integer(PIPE_DN)
        .expect("row")
        .expect("DN row");
    let mark = host.undo_depth();

    // The user opens the pipe dialog and picks DN 50.
    assert!(run(&mut host, &format!("SPRI_EDIT {}", handle.value())));
    submit_dialog(&mut host, &[("dn", number(50.0))]);
    calc(&mut host);

    let edited = {
        let project = project(&host);
        let pipe = project.network.pipes.get(&id).expect("model pipe").clone();
        let results = project.results.as_ref().expect("results");
        (
            pipe.nominal_dn,
            pipe.material.clone(),
            pipe.inner_diameter.mm(),
            results.pipe.get(&id).expect("pipe result").flow.l_min(),
        )
    };
    assert_eq!(pipe_stamp(&mut host, handle).nominal_dn_mm, Some(50));
    assert_eq!(edited.0, 50);
    assert_ne!(
        edited.3, before.4,
        "control: the DN change reaches the solved flow"
    );

    // Undo everything the edit and its calculation produced.
    host.undo_to(mark);
    assert_eq!(
        pipe_stamp(&mut host, handle).nominal_dn_mm,
        Some(25),
        "the stamp is back to DN 25"
    );
    assert_eq!(
        persist::read_element_record(&host, id.as_uuid())
            .expect("read record")
            .expect("pipe record")
            .integer(PIPE_DN)
            .expect("row")
            .expect("DN row"),
        before_record_dn,
        "the Properties record is back to DN 25"
    );
    {
        let project = project(&host);
        let pipe = project.network.pipes.get(&id).expect("model pipe");
        assert_eq!(pipe.nominal_dn, before.1, "the stored model is DN 25");
        assert_eq!(pipe.material, before.2, "the stored series is unchanged");
        assert!(
            (pipe.inner_diameter.mm() - before.3).abs() < 1e-6,
            "the stored bore is the DN 25 one again ({} instead of {})",
            pipe.inner_diameter.mm(),
            before.3
        );
        assert_eq!(
            project
                .results
                .as_ref()
                .expect("results")
                .pipe
                .get(&id)
                .expect("pipe result")
                .flow
                .l_min(),
            before.4,
            "the stored results are the pre-edit run"
        );
    }

    // Redo re-applies the edit and its result.
    host.redo_all();
    assert_eq!(pipe_stamp(&mut host, handle).nominal_dn_mm, Some(50));
    let redone = {
        let project = project(&host);
        let pipe = project.network.pipes.get(&id).expect("model pipe");
        (
            pipe.nominal_dn,
            pipe.inner_diameter.mm(),
            project
                .results
                .as_ref()
                .expect("results")
                .pipe
                .get(&id)
                .expect("pipe result")
                .flow
                .l_min(),
        )
    };
    assert_eq!((redone.0, redone.1), (edited.0, edited.2));
    assert!(
        (redone.2 - edited.3).abs() < 1e-9,
        "redo restores the result"
    );

    // The next command reads the restored value, not a session leftover
    // (after redo the drawing is the edited one again).
    calc(&mut host);
    assert_eq!(
        pipe_stamp(&mut host, handle).nominal_dn_mm,
        Some(50),
        "SPRI_CALC re-applies no old session value"
    );
    assert!((project(&host).header.design_density_mm_min - before.0).abs() < 1e-9);

    // And undoing again takes it back for good.
    host.undo_to(mark);
    assert_eq!(pipe_stamp(&mut host, handle).nominal_dn_mm, Some(25));
    calc(&mut host);
    assert_eq!(
        pipe_stamp(&mut host, handle).nominal_dn_mm,
        Some(25),
        "SPRI_CALC after undo re-applies nothing"
    );
}

// ---------------------------------------------------------------------------
// Undo case b — one element edit is one undo step
// ---------------------------------------------------------------------------

/// A user edit is one action, so one Ctrl+Z must take it back. Today the
/// dispatch splits it into four host steps, in this order (oldest first):
/// `Open Sprink` (record back-fill), `SPRI: edit` (the stamps), `Update XRecord`
/// (the stale-results flag) and `Pipe labels` (the drafting labels). One undo
/// therefore reverts the labels only: the drawing shows the old DN next to the
/// edited pipe, and a second undo clears the "results out of date" flag while
/// the edit is still in place — old results presented as current.
#[test]
fn one_element_edit_is_one_undo_step() {
    let mut host = support::build_tree().expect("tree demo");
    calc(&mut host);
    let handle = pipe_with_dn_and_flow(&mut host, 25).0;
    let id = pipe_stamp(&mut host, handle).id;
    let mark = host.undo_depth();

    assert!(run(&mut host, &format!("SPRI_EDIT {}", handle.value())));
    submit_dialog(&mut host, &[("dn", number(50.0))]);

    // Each command is one step (lib.rs dispatch): opening the dialog may
    // back-fill records (`SPRI_EDIT`), and the apply carries the stamps, the
    // stale flag and the labels together (`SPRI_EDIT_APPLY`).
    let labels = labels_after(&host, mark);
    assert_eq!(
        labels.last().map(String::as_str),
        Some("SPRI_EDIT_APPLY"),
        "the edit is one labelled undo step: {labels:?}"
    );
    assert!(
        labels.iter().all(|label| label.starts_with("SPRI_EDIT")),
        "no separate label/stale-flag steps: {labels:?}"
    );

    host.undo();
    assert_eq!(
        pipe_stamp(&mut host, handle).nominal_dn_mm,
        Some(25),
        "one undo takes the edit back"
    );

    // The same for the calculation: it is already grouped (`calc::store_results`
    // pushes one label), pinned here so a later refactor keeps it.
    calc(&mut host);
    let mark = host.undo_depth() - 1;
    assert_eq!(
        labels_after(&host, mark),
        vec!["SPRI_CALC".to_string()],
        "one calculation, one undo step"
    );
    assert_eq!(
        project(&host).network.pipes.get(&id).map(|p| p.nominal_dn),
        Some(25),
        "the undone edit stays undone in the next calculation"
    );
}

/// The wrong-result half of the same finding: undo the two steps the edit
/// leaves above `SPRI: edit` and the stale flag is gone while the edited DN
/// still feeds the stored (old) results.
#[test]
fn undoing_one_step_after_an_edit_leaves_the_results_unflagged() {
    let mut host = support::build_tree().expect("tree demo");
    calc(&mut host);
    let handle = pipe_with_dn_and_flow(&mut host, 25).0;

    assert!(run(&mut host, &format!("SPRI_EDIT {}", handle.value())));
    submit_dialog(&mut host, &[("dn", number(50.0))]);

    let stale = |host: &support::HeadlessHost| {
        project(host)
            .legacy
            .get(STALE_KEY)
            .and_then(serde_json::Value::as_bool)
            == Some(true)
    };
    assert!(stale(&host), "control: the edit marks the results stale");

    // Undo until the drawing no longer carries the edit: at every step the
    // stored results must still be marked out of date while the edited DN is
    // in the drawing.
    let mut steps = 0;
    loop {
        let dn = pipe_stamp(&mut host, handle).nominal_dn_mm;
        // Back at the calculated DN, the results are current again.
        if dn == Some(25) {
            break;
        }
        assert!(
            stale(&host),
            "undo step {steps}: the pipe is still DN {dn:?} but the stored results are \
             presented as current"
        );
        assert!(host.undo().is_some(), "the edit must be undoable");
        steps += 1;
        assert!(steps < 8, "the edit never comes back");
    }
    assert_eq!(steps, 1, "one user edit is one undo step (it took {steps})");
}

// ---------------------------------------------------------------------------
// Undo case c — the calculation is one step; undo restores results and labels
// ---------------------------------------------------------------------------

/// `SPRI_CALC` writes the results, the result rows and the label/colour
/// overlay in one undo group (`calc::store_results` `push_undo`, dispatch
/// `grouped`). Undo must bring back the previous result set **and** its
/// display; redo must put the new one back. No half-updated stamp/record may
/// remain.
#[test]
fn undo_of_a_calculation_restores_results_and_labels() {
    let mut host = support::build_tree().expect("tree demo");
    calc(&mut host);
    let first_results = project(&host).results.clone().expect("first results");
    let first_texts = display_texts(&host);
    let (emitter_uuid, id) =
        stamped_handles(&mut host, |stamp| matches!(stamp, EntityStamp::Emitter(_)))
            .first()
            .map(|(handle, stamp)| (stamp.id().expect("emitter id"), *handle))
            .expect("a sprinkler");
    let emitter_id = spri_model::EmitterId::from_uuid(emitter_uuid);

    // A Properties edit (K factor) between the two runs.
    let mut stamp = match persist::read_stamp(&host, id).expect("read stamp") {
        Some(EntityStamp::Emitter(stamp)) => stamp,
        other => panic!("expected a sprinkler stamp, got {other:?}"),
    };
    assert_eq!(stamp.id, emitter_id);
    stamp.k_factor_lpm_bar_n = Some(200.0);
    persist::write_stamp(&mut host, id, &EntityStamp::Emitter(stamp)).expect("write K");
    // The real host closes the write's scope at the command boundary.
    host.finish_undo_step();

    let mark = host.undo_depth();
    calc(&mut host);
    assert_eq!(
        labels_after(&host, mark),
        vec!["SPRI_CALC".to_string()],
        "one calculation is one undo step"
    );
    let second_results = project(&host).results.clone().expect("second results");
    assert_ne!(
        second_results, first_results,
        "control: the K change reaches the results"
    );
    let second_texts = display_texts(&host);

    host.undo();
    assert_eq!(
        project(&host).results.as_ref(),
        Some(&first_results),
        "undo restores the whole previous result set"
    );
    assert_eq!(
        display_texts(&host),
        first_texts,
        "… and its display overlay"
    );
    {
        // The K edit is in the drawing (stamp and record), not in the stored
        // model: the model is the previous gather's, and only a new SPRI_CALC
        // updates it. That is the real host's split, not a lost copy.
        let stamp = match persist::read_stamp(&host, id).expect("read stamp") {
            Some(EntityStamp::Emitter(stamp)) => stamp,
            other => panic!("expected a sprinkler stamp, got {other:?}"),
        };
        assert!(
            (stamp.k_factor_lpm_bar_n.expect("K") - 200.0).abs() < 1e-9,
            "the K edit itself stays (undo only takes back the calculation)"
        );
    }
    // No half-updated record: the stored pressure row belongs to the old run.
    let record = persist::read_element_record(&host, emitter_uuid)
        .expect("read record")
        .expect("emitter record");
    let stored_pressure = first_results
        .emitter
        .get(&emitter_id)
        .expect("emitter result")
        .pressure
        .bar();
    let row = record
        .real(SPRINKLER_PRESSURE)
        .expect("row")
        .expect("pressure row");
    assert!(
        (row - stored_pressure).abs() < 1e-6,
        "the record row matches the restored results ({row} vs {stored_pressure})"
    );

    host.redo();
    assert_eq!(
        project(&host).results.as_ref(),
        Some(&second_results),
        "redo restores the calculation"
    );
    assert_eq!(display_texts(&host), second_texts);
}

// ---------------------------------------------------------------------------
// Undo case d — a sprinkler dialog edit (K, coverage, density)
// ---------------------------------------------------------------------------

/// Sprinkler K, coverage and density live on the stamp `extra` map, in the
/// record rows and in the model. The dialog writes them; undo must restore all
/// three copies and the requirement the calculation derives from them.
#[test]
fn undo_restores_a_sprinkler_dialog_edit() {
    let mut host = support::build_tree().expect("tree demo");
    calc(&mut host);
    let (handle, emitter_uuid) = stamped_handles(&mut host, |stamp| {
        matches!(stamp, EntityStamp::Emitter(emitter) if emitter.design_area_number.is_some())
    })
    .first()
    .map(|(handle, stamp)| (*handle, stamp.id().expect("emitter id")))
    .expect("a design-area sprinkler");
    let emitter_id = spri_model::EmitterId::from_uuid(emitter_uuid);

    let before = {
        let project = project(&host);
        let emitter = project
            .network
            .emitters
            .get(&emitter_id)
            .expect("model emitter");
        (
            emitter.k_factor.l_min_bar(),
            emitter.coverage_area_m2,
            emitter.density_mm_min,
        )
    };
    let mark = host.undo_depth();
    assert!(run(&mut host, &format!("SPRI_EDIT {}", handle.value())));
    submit_dialog(
        &mut host,
        &[
            ("k", number(200.0)),
            ("area", number(9.0)),
            ("density", number(6.0)),
        ],
    );
    calc(&mut host);

    let after = {
        let project = project(&host);
        let emitter = project
            .network
            .emitters
            .get(&emitter_id)
            .expect("model emitter");
        (
            emitter.k_factor.l_min_bar(),
            emitter.coverage_area_m2,
            emitter.density_mm_min,
        )
    };
    assert!((after.0 - 200.0).abs() < 1e-9, "control: K edited");
    assert_eq!(after.1, Some(9.0), "control: coverage edited");
    assert_eq!(after.2, Some(6.0), "control: density edited");

    host.undo_to(mark);
    {
        let project = project(&host);
        let emitter = project
            .network
            .emitters
            .get(&emitter_id)
            .expect("model emitter");
        assert!(
            (emitter.k_factor.l_min_bar() - before.0).abs() < 1e-9,
            "the model K is back"
        );
        assert_eq!(
            emitter.coverage_area_m2, before.1,
            "the model coverage is back"
        );
        assert_eq!(
            emitter.density_mm_min, before.2,
            "the model density is back"
        );
    }
    // The requirement lines read the same copies the solver used.
    assert!(run(&mut host, "SPRI_CHECK"));
    let lines = spri_ocs::calc::requirement_lines(&mut host);
    assert!(
        lines
            .iter()
            .any(|line| line.contains(&format!("k={:.1}", before.0))),
        "the next check sees the restored K: {lines:?}"
    );
    let record = persist::read_element_record(&host, emitter_uuid)
        .expect("read record")
        .expect("emitter record");
    assert_eq!(
        record.real(SPRINKLER_COVERAGE).expect("row"),
        before.1,
        "the Properties row is back"
    );
}

// ---------------------------------------------------------------------------
// Undo case e — a valve edit (kind, equivalent length, from-table)
// ---------------------------------------------------------------------------

#[test]
fn undo_restores_a_valve_dialog_edit() {
    let mut host = support::build_tree().expect("tree demo");
    assert!(run(
        &mut host,
        "SPRI_VALVE_APPLY gate|0|1||2.500000,0.000000,4.000000"
    ));
    assert!(host.take_errors().is_empty());
    calc(&mut host);
    let (handle, valve_uuid) =
        stamped_handles(&mut host, |stamp| matches!(stamp, EntityStamp::Valve(_)))
            .first()
            .map(|(handle, stamp)| (*handle, stamp.id().expect("valve id")))
            .expect("a valve");
    let valve_id = spri_model::ValveId::from_uuid(valve_uuid);
    let before = {
        let project = project(&host);
        let valve = project
            .network
            .valves
            .get(&valve_id)
            .expect("model valve")
            .clone();
        (
            valve.kind,
            valve.use_table,
            valve.equivalent_length_m.map(|length| length.m()),
        )
    };
    let mark = host.undo_depth();

    assert!(run(&mut host, &format!("SPRI_EDIT {}", handle.value())));
    submit_dialog(
        &mut host,
        &[
            (
                "kind",
                DialogValue::Choice {
                    text: "butterfly".to_string(),
                    index: 2,
                },
            ),
            ("aequi", number(2.5)),
            ("aequi_auto", DialogValue::Bool(false)),
        ],
    );
    calc(&mut host);
    {
        let project = project(&host);
        let valve = project.network.valves.get(&valve_id).expect("model valve");
        assert_ne!(valve.kind, before.0, "control: the kind changed");
        assert!(!valve.use_table, "control: from-table switched off");
    }

    host.undo_to(mark);
    let after = {
        let project = project(&host);
        let valve = project
            .network
            .valves
            .get(&valve_id)
            .expect("model valve")
            .clone();
        (
            valve.kind,
            valve.use_table,
            valve.equivalent_length_m.map(|length| length.m()),
        )
    };
    assert_eq!(after, before, "every valve copy is back");
    let stamp = match persist::read_stamp(&host, handle).expect("read stamp") {
        Some(EntityStamp::Valve(stamp)) => stamp,
        other => panic!("expected a valve stamp, got {other:?}"),
    };
    assert_eq!(
        stamp.extra.get("aequi").map(String::as_str),
        Some("0.000000")
    );
    assert_eq!(stamp.extra.get("aequi_auto").map(String::as_str), Some("1"));
}

// ---------------------------------------------------------------------------
// Undo case f — a design-area membership edit
// ---------------------------------------------------------------------------

/// Picking a sprinkler out of the current design area changes the model's
/// `members`/`sprinkler_count` and the emitter stamp's `area=`. Undo restores
/// the membership and the run that solved it.
#[test]
fn undo_restores_a_design_area_membership_edit() {
    let mut host = support::build_tree().expect("tree demo");
    calc(&mut host);
    let (handle, emitter_uuid) = stamped_handles(&mut host, |stamp| {
        matches!(stamp, EntityStamp::Emitter(emitter) if emitter.design_area_number.as_deref() == Some("1"))
    })
    .first()
    .map(|(handle, stamp)| (*handle, stamp.id().expect("emitter id")))
    .expect("a member");
    let emitter_id = spri_model::EmitterId::from_uuid(emitter_uuid);
    let before = {
        let project = project(&host);
        let area = project.design_areas.first().expect("area");
        (
            area.members.clone(),
            area.sprinkler_count,
            project.results.clone().expect("results"),
        )
    };
    let mark = host.undo_depth();

    assert!(run(
        &mut host,
        &format!("SPRI_DESIGNAREA_PICK 1|{}", handle.value())
    ));
    assert!(host.take_errors().is_empty());
    calc(&mut host);
    {
        let project = project(&host);
        let area = project.design_areas.first().expect("area");
        assert!(
            !area.members.contains(&emitter_id),
            "control: the head left the area"
        );
        assert_ne!(project.results.as_ref(), Some(&before.2));
    }

    host.undo_to(mark);
    {
        let project = project(&host);
        let area = project.design_areas.first().expect("area");
        assert_eq!(area.members, before.0, "the membership is back");
        assert_eq!(area.sprinkler_count, before.1, "the cached count is back");
        assert_eq!(project.results.as_ref(), Some(&before.2));
    }
    let stamp = match persist::read_stamp(&host, handle).expect("read stamp") {
        Some(EntityStamp::Emitter(stamp)) => stamp,
        other => panic!("expected a sprinkler stamp, got {other:?}"),
    };
    assert_eq!(stamp.design_area_number.as_deref(), Some("1"));

    // Redo re-applies the pick, its stamp write and the calculation.
    host.redo_all();
    assert!(
        !project(&host).design_areas[0].members.contains(&emitter_id),
        "the head left the area again"
    );
    let stamp = match persist::read_stamp(&host, handle).expect("read stamp") {
        Some(EntityStamp::Emitter(stamp)) => stamp,
        other => panic!("expected a sprinkler stamp, got {other:?}"),
    };
    assert_eq!(stamp.design_area_number, None);
}

// ---------------------------------------------------------------------------
// Undo case g — project settings (the project dialog's OK writer)
// ---------------------------------------------------------------------------

/// `SPRI_PROJECT_APPLY` writes the header and the plugin settings through
/// `persist_to_drawing` (one undo group). The calculation reads both, the
/// report reads the run snapshot. Undo must restore header, settings, the
/// design-basis snapshot the edit invalidated, and the results.
#[test]
fn undo_restores_a_project_settings_edit() {
    let mut host = support::build_tree().expect("tree demo");
    calc(&mut host);
    let before = {
        let project = project(&host);
        (
            project.header.clone(),
            project.legacy.get(setup::SETTINGS_KEY).cloned(),
            project.tables.standard_basis.clone(),
            project.results.clone().expect("results"),
        )
    };
    let mark = host.undo_depth();

    // The project dialog's OK: header + settings.
    let (mut header, mut settings) = setup::current_state();
    header.standard = Standard::Vds.label().to_string();
    header.hazard_class = "LH".to_string();
    header.design_density_mm_min = 5.0;
    header.design_area_m2 = 84.0;
    settings.standard = Standard::Vds;
    settings.system = setup::SystemType::Dry;
    setup::persist_to_drawing(&mut host, &header, &settings).expect("store the settings");
    calc(&mut host);
    let edited = project(&host);
    assert!((edited.header.design_density_mm_min - 5.0).abs() < 1e-9);
    assert_eq!(
        edited
            .legacy
            .get(setup::SETTINGS_KEY)
            .and_then(|value| value.get("system"))
            .and_then(serde_json::Value::as_str),
        Some("dry"),
        "control: the settings reached the project record"
    );
    assert_ne!(edited.results.as_ref(), Some(&before.3));

    host.undo_to(mark);
    let after = project(&host);
    assert_eq!(after.header, before.0, "the header is back");
    assert_eq!(
        after.legacy.get(setup::SETTINGS_KEY).cloned(),
        before.1,
        "the plugin settings are back"
    );
    assert_eq!(
        after.tables.standard_basis, before.2,
        "the design-basis snapshot is back (the edit invalidated it)"
    );
    assert_eq!(
        after.results.as_ref(),
        Some(&before.3),
        "the stored run is back"
    );

    // Redo re-applies the header, the settings and the invalidated basis.
    host.redo_all();
    let redone = project(&host);
    assert_eq!(
        (
            redone.header.standard.as_str(),
            redone.header.design_density_mm_min
        ),
        (header.standard.as_str(), 5.0),
        "the redo puts the edited header back"
    );
    assert_eq!(
        redone
            .legacy
            .get(setup::SETTINGS_KEY)
            .and_then(|value| value.get("system"))
            .and_then(serde_json::Value::as_str),
        Some("dry")
    );

    // The next command sees the restored settings, not the dialog session.
    host.undo_to(mark);
    calc(&mut host);
    assert_eq!(project(&host).header, before.0);
}

// ---------------------------------------------------------------------------
// Undo case a (series) — a pipe-series edit survives undo and redo in every copy
// ---------------------------------------------------------------------------

/// The series decides the bore and every fitting's equivalent length. The
/// dialog's series choice must travel back through undo as a whole: stamp,
/// record row, stored model (material + bore) and the solved results.
#[test]
fn undo_and_redo_restore_a_pipe_series_edit() {
    let mut host = support::build_tree().expect("tree demo");
    calc(&mut host);
    let handle = pipe_with_dn_and_flow(&mut host, 32).0;
    let id = pipe_stamp(&mut host, handle).id;
    // The stamp may carry the legacy alias `DIN` while the model holds the
    // catalog id it resolves to; both are captured separately.
    let before_stamp_series = pipe_stamp(&mut host, handle).series;
    let before_record_series = persist::read_element_record(&host, id.as_uuid())
        .expect("read record")
        .expect("pipe record")
        .text("Pipe series")
        .expect("row")
        .map(str::to_string);
    let before = {
        let project = project(&host);
        let pipe = &project.network.pipes[&id];
        (
            pipe.material.clone(),
            pipe.inner_diameter.mm(),
            pipe.inner_diameter_override,
            project.results.as_ref().expect("results").pipe[&id]
                .flow
                .l_min(),
        )
    };
    let mark = host.undo_depth();

    assert!(run(&mut host, &format!("SPRI_EDIT {}", handle.value())));
    let mut dialog = host.interactive.take().expect("pipe dialog");
    let series_control = dialog
        .modal_dialog()
        .expect("dialog")
        .rows
        .iter()
        .flat_map(|row| row.controls.iter())
        .find(|control| {
            matches!(control,
                ocs_plugin_api::dialog::DialogControl::Choice { id, .. } if id == "series")
        })
        .cloned()
        .expect("the dialog has a pipe-series choice");
    let index = match series_control {
        ocs_plugin_api::dialog::DialogControl::Choice {
            options,
            default_index,
            ..
        } => (default_index + 1) % options.len(),
        _ => unreachable!(),
    };
    let mut values = HashMap::new();
    values.insert(
        "series".to_string(),
        DialogValue::Choice {
            index,
            text: String::new(),
        },
    );
    let apply = match dialog.on_dialog_response(DialogResponse::Submitted(values)) {
        CommandStep::Dispatch(payload) => payload,
        other => panic!("the pipe dialog must dispatch an apply command, got {other:?}"),
    };
    assert!(run(&mut host, &apply), "apply the series");
    assert!(host.take_errors().is_empty());
    calc(&mut host);

    let edited_series = {
        let project = project(&host);
        let pipe = &project.network.pipes[&id];
        assert_ne!(
            pipe.material, before.0,
            "control: the dialog changed the series"
        );
        pipe.material.clone()
    };
    assert_eq!(pipe_stamp(&mut host, handle).series, edited_series);

    // Undo everything: the series, the bore and the result are back.
    host.undo_to(mark);
    {
        let project = project(&host);
        let pipe = &project.network.pipes[&id];
        assert_eq!(pipe.material, before.0, "the stored series is back");
        assert!(
            (pipe.inner_diameter.mm() - before.1).abs() < 1e-6,
            "the stored bore is the old series' one"
        );
        assert_eq!(pipe.inner_diameter_override, before.2);
        assert_eq!(
            project.results.as_ref().expect("results").pipe[&id]
                .flow
                .l_min(),
            before.3,
            "the stored results are the pre-edit run"
        );
    }
    assert_eq!(
        pipe_stamp(&mut host, handle).series,
        before_stamp_series,
        "the stamp series is back"
    );
    assert_eq!(
        persist::read_element_record(&host, id.as_uuid())
            .expect("read record")
            .expect("pipe record")
            .text("Pipe series")
            .expect("row")
            .map(str::to_string),
        before_record_series,
        "the Properties row is back"
    );

    // Redo re-applies the series edit.
    host.redo_all();
    assert_eq!(pipe_stamp(&mut host, handle).series, edited_series);
    assert_eq!(
        project(&host).network.pipes[&id].material,
        edited_series,
        "the stored model follows the redo"
    );
}
