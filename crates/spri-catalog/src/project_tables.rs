//! Conversion between the parsed catalogs and the project-owned table
//! snapshots in [`spri_model::ProjectTables`].
//!
//! The solver never calls this module. It runs only when the user chooses an
//! entry, at import, or during one-time migration — the library is read here
//! and then copied into the project.

use spri_model::{
    now_unix_s, EquivalentRow, EquivalentTableSnapshot, MigrationRecord, PipeVariantSnapshot,
    PremixSnapshot, Project, ProjectTables, PumpSnapshot, TableProvenance, TableSource,
    UnresolvedTable, VariantRow,
};

use crate::aequival::{AequivalFile, EquivalentLengthTable, PipeVariant};
use crate::open_tables::OpenEquivalentTable;

/// A snapshot of one parsed `AEQUIVAL`/built-in table.
pub fn from_equivalent_table(
    table: &EquivalentLengthTable,
    source: TableSource,
    version: impl Into<String>,
    taken_by: impl Into<String>,
) -> EquivalentTableSnapshot {
    let rows = table
        .rows()
        .iter()
        .map(|row| EquivalentRow {
            dn: row.dn,
            inner_diameter_mm: row.inner_diameter_mm,
            tee_m: row.tee_m,
            elbow_welded_m: row.elbow_welded_m,
            elbow_screwed_m: row.elbow_m,
            elbow_45_m: None,
            gate_m: row.gate_m,
            check_m: row.check_m,
            wet_alarm_m: row.wet_alarm_m,
            dry_alarm_m: row.dry_alarm_m,
            deluge_m: row.deluge_m,
        })
        .collect();
    let mut snapshot = EquivalentTableSnapshot::new(
        TableProvenance::new(source, table.name.clone(), version, taken_by),
        rows,
    );
    snapshot.refresh_hash();
    snapshot
}

/// The more conservative of a table's valve length and the longest length any
/// manufacturer in the open valve data publishes for that kind and size: the
/// default when no particular valve is chosen.
fn conservative_valve_m(table_m: f64, kind: crate::open_valves::OpenValveKind, dn: i32) -> f64 {
    crate::open_valves::open_valve_max_c120(kind, dn).map_or(table_m, |max| table_m.max(max))
}

/// A snapshot of one published open table. Its check and alarm valve columns
/// take the more conservative of the table value and the published
/// manufacturer data ([`crate::open_valves::open_valve_max_c120`]).
pub fn from_open_table(open: &OpenEquivalentTable) -> EquivalentTableSnapshot {
    use crate::open_valves::OpenValveKind as Kind;
    let source = TableSource::OpenTable {
        file: open.file.to_string(),
        slug: open.slug.clone(),
        id: open.table.id,
    };
    let mut snapshot = from_equivalent_table(
        &open.table,
        source,
        format!("{} {}", open.source.edition, open.source.retrieved),
        "open table",
    );
    for row in &mut snapshot.rows {
        row.check_m = conservative_valve_m(row.check_m, Kind::Check, row.dn);
        row.wet_alarm_m = conservative_valve_m(row.wet_alarm_m, Kind::WetAlarm, row.dn);
        row.dry_alarm_m = conservative_valve_m(row.dry_alarm_m, Kind::DryAlarm, row.dn);
        row.deluge_m = conservative_valve_m(row.deluge_m, Kind::Deluge, row.dn);
    }
    snapshot.refresh_hash();
    snapshot
}

/// A snapshot of the built-in default table — the **one** default used by
/// native migration. Replace this function's body when
/// the built-in default is swapped for an open table.
pub fn native_default_table() -> EquivalentTableSnapshot {
    let table = crate::aequival::default_equivalent_table();
    from_equivalent_table(
        &table,
        TableSource::BuiltIn { table_id: table.id },
        "built-in",
        "native default",
    )
}

/// A fresh [`ProjectTables`] for a new native project.
pub fn native_default_tables() -> ProjectTables {
    let mut tables = ProjectTables::default();
    tables.set_equivalent_table(native_default_table());
    tables
}

/// A snapshot of one pipe-size variant.
pub fn from_pipe_variant(
    variant: &PipeVariant,
    standard: &str,
    taken_by: impl Into<String>,
) -> PipeVariantSnapshot {
    use crate::open_valves::OpenValveKind as Kind;
    let rows = variant
        .rows
        .iter()
        .map(|row| VariantRow {
            dn: row.dn,
            inner_diameter_mm: row.inner_diameter_mm,
            tee_m: row.tee_m,
            elbow90_m: row.elbow90_m,
            elbow90_screwed_m: row.elbow90_screwed_m,
            elbow45_m: row.elbow45_m,
            gate_m: row.gate_m,
            // The conservative default, as in `from_open_table`.
            check_m: conservative_valve_m(row.check_m, Kind::Check, row.dn),
            wet_alarm_m: conservative_valve_m(row.wet_alarm_m, Kind::WetAlarm, row.dn),
            dry_alarm_m: conservative_valve_m(row.dry_alarm_m, Kind::DryAlarm, row.dn),
            deluge_m: conservative_valve_m(row.deluge_m, Kind::Deluge, row.dn),
        })
        .collect();
    let mut snapshot = PipeVariantSnapshot::new(
        TableProvenance::new(
            TableSource::PipeVariant {
                standard: standard.to_string(),
                series: variant.id.to_string(),
            },
            variant.label,
            "built-in",
            taken_by,
        ),
        standard,
        variant.id,
        rows,
    );
    snapshot.refresh_hash();
    snapshot
}

/// A snapshot of a project pump's already-stored curve.
pub fn pump_snapshot_from_curve(
    pump_id: impl Into<String>,
    name: impl Into<String>,
    curve: &[spri_model::CurvePoint],
    duty_point: Option<spri_model::CurvePoint>,
    source: TableSource,
    version: impl Into<String>,
    taken_by: impl Into<String>,
) -> PumpSnapshot {
    let pump_id = pump_id.into();
    let name = name.into();
    let mut snapshot = PumpSnapshot {
        provenance: TableProvenance::new(source, name.clone(), version, taken_by),
        pump_id,
        name,
        curve: curve.to_vec(),
        duty_point,
    };
    snapshot.refresh_hash();
    snapshot
}

/// A snapshot of a project premix selection.
pub fn premix_snapshot(
    reference: spri_model::PremixRef,
    points: Vec<spri_model::PremixPoint>,
    file: impl Into<String>,
    taken_by: impl Into<String>,
) -> PremixSnapshot {
    let mut snapshot = PremixSnapshot {
        provenance: TableProvenance::new(
            TableSource::PremixCatalog {
                file: file.into(),
                premix_id: reference.id,
            },
            reference.name.clone(),
            "project",
            taken_by,
        ),
        reference,
        points,
    };
    snapshot.refresh_hash();
    snapshot
}

/// Parse a legacy conversion-table reference: the drawing's
/// `dwg.project.conversionTableID` or, for a `Sprink.dat` import, line 27's
/// `conversionTableID` (1-based). The importers store both as the raw
/// field value.
pub fn legacy_table_id(project: &Project) -> Option<i32> {
    let value = project
        .legacy
        .get("dwg.project.conversionTableID")
        .or_else(|| project.legacy.get("dat.line27")?.get("conversionTableID"))?;
    if let Some(text) = value.as_str() {
        text.trim().parse().ok()
    } else {
        value.as_i64().map(|number| number as i32)
    }
}

/// Fill a schema-1 project's `tables` from the current library.
///
/// `library` is the parsed `AEQUIVAL.dat` if one is available. A project with
/// a positive legacy table id that is absent from the library is
/// recorded as [`UnresolvedTable`] and is **not** replaced by the built-in
/// default. A native project with no reference gets the one native default.
///
/// Returns non-fatal warnings for the migration notice.
pub fn migrate_native_tables(project: &mut Project, library: Option<&AequivalFile>) -> Vec<String> {
    let standard = project.header.standard.clone();
    migrate_native_tables_with_standard(project, library, &standard)
}

/// [`migrate_native_tables`] with an explicit pipe standard (the plugin
/// passes the **settings** standard, the one `apply_stored_fittings` and the
/// solver use). This is the one source for the standard: a header-only change
/// must not capture a different variant set than the calculation reads.
pub fn migrate_native_tables_with_standard(
    project: &mut Project,
    library: Option<&AequivalFile>,
    standard: &str,
) -> Vec<String> {
    let mut warnings = Vec::new();
    let mut sources = Vec::new();
    let mut changed = false;

    // A project with a table reference but no configured library resolves
    // against the built-in default table (the only table there is); a real library
    // always wins and an unknown id stays unresolved.
    let built_in;
    let library = match library {
        Some(library) => Some(library),
        None => {
            built_in = AequivalFile::built_in();
            Some(&built_in)
        }
    };

    if project.tables.equivalent_length.is_none() {
        match legacy_table_id(project).filter(|id| *id > 0) {
            Some(id) => {
                match library.and_then(|file| file.tables.iter().find(|table| table.id == id)) {
                    Some(table) => {
                        let source = TableSource::Aequival {
                            file: "AEQUIVAL.dat".to_string(),
                            table_id: id,
                        };
                        let snapshot = from_equivalent_table(table, source, "library", "migration");
                        sources.push(format!("AEQUIVAL table {id}: {}", snapshot.provenance.name));
                        project.tables.set_equivalent_table(snapshot);
                    }
                    None if crate::open_tables::open_equivalent_table(id).is_ok() => {
                        // No AEQUIVAL.dat with this id: the shipped open table with the same
                        // id (re-sourced from the published standard) is the drawing's table.
                        // Id 1 = VdS table, EN 10255 to DN 25 / EN 10220 from DN 32
                        // (DN 32 = 37.8 mm, not the 35.9 mm of the EN 10255 default).
                        let open = crate::open_tables::open_equivalent_table(id)
                            .expect("checked in the guard");
                        let snapshot = from_open_table(&open);
                        sources.push(format!("open table {id}: {}", snapshot.provenance.name));
                        project.tables.set_equivalent_table(snapshot);
                    }
                    None => {
                        let source = TableSource::Aequival {
                            file: "AEQUIVAL.dat".to_string(),
                            table_id: id,
                        };
                        project.tables.unresolved.push(UnresolvedTable {
                            source,
                            reason: format!("AEQUIVAL table ID {id} is not in the current library"),
                        });
                        warnings.push(format!(
                        "AEQUIVAL table ID {id} referenced by the drawing is not in the library"
                    ));
                    }
                }
            }
            None => {
                // A native project with an explicit series copies that series; a
                // project with no series gets the single native default.
                let mut variants = Vec::new();
                for series in project
                    .network
                    .pipes
                    .values()
                    .filter_map(|pipe| pipe.material.as_deref())
                    .chain(
                        project
                            .network
                            .emitters
                            .values()
                            .filter_map(|emitter| emitter.connection.as_ref())
                            .filter_map(|connection| connection.series.as_deref()),
                    )
                {
                    let series = series.trim();
                    if series.is_empty() || series.eq_ignore_ascii_case("DIN") {
                        continue;
                    }
                    if variants
                        .iter()
                        .any(|id: &String| id.eq_ignore_ascii_case(series))
                    {
                        continue;
                    }
                    match crate::aequival::pipe_variant(standard, series) {
                        Some(variant) => {
                            let snapshot = from_pipe_variant(&variant, standard, "migration");
                            sources.push(format!(
                                "pipe series {}: {}",
                                snapshot.series, snapshot.provenance.name
                            ));
                            project.tables.set_pipe_variant(snapshot);
                            variants.push(series.to_string());
                        }
                        None => {
                            project.tables.unresolved.push(UnresolvedTable {
                                source: TableSource::PipeVariant {
                                    standard: standard.to_string(),
                                    series: series.to_string(),
                                },
                                reason: format!(
                                    "pipe series '{series}' is not in the current catalog"
                                ),
                            });
                            warnings.push(format!(
                                "pipe series '{series}' is not in the current catalog"
                            ));
                        }
                    }
                }
                // The two fills are independent: a project
                // may select pipe series *and* still have pipes without one.
                // Capture the built-in default whenever the equivalent table
                // is still empty after the variant loop, otherwise those
                // pipes find no inner diameter and the calculation refuses the
                // whole drawing.
                if project.tables.equivalent_length.is_none() {
                    let snapshot = native_default_table();
                    sources.push(format!("built-in table: {}", snapshot.provenance.name));
                    warnings.push(
                        "project had no table reference; the built-in default table was captured"
                            .to_string(),
                    );
                    project.tables.set_equivalent_table(snapshot);
                    changed = true;
                }
            }
        }
    }

    // Every selected pipe series must have its own project row set. A series
    // chosen after the project record was first created is captured here, not
    // resolved from the library during the calculation.
    let mut seen_series: Vec<String> = project
        .tables
        .pipe_variants
        .iter()
        .map(|v| v.series.clone())
        .collect();
    for pipe_series in project
        .network
        .pipes
        .values()
        .filter_map(|pipe| pipe.material.as_deref())
        .chain(
            project
                .network
                .emitters
                .values()
                .filter_map(|emitter| emitter.connection.as_ref())
                .filter_map(|connection| connection.series.as_deref()),
        )
    {
        let series = pipe_series.trim();
        if series.is_empty() || series.eq_ignore_ascii_case("DIN") {
            continue;
        }
        if seen_series
            .iter()
            .any(|seen| seen.eq_ignore_ascii_case(series))
        {
            continue;
        }
        match crate::aequival::pipe_variant(standard, series) {
            Some(variant) => {
                let snapshot = from_pipe_variant(&variant, standard, "migration");
                sources.push(format!(
                    "pipe series {}: {}",
                    snapshot.series, snapshot.provenance.name
                ));
                project.tables.set_pipe_variant(snapshot);
                seen_series.push(series.to_string());
                changed = true;
            }
            None => {
                let already = project.tables.unresolved.iter().any(|entry| {
                    matches!(&entry.source, TableSource::PipeVariant { series: existing, .. } if existing.eq_ignore_ascii_case(series))
                });
                if !already {
                    project.tables.unresolved.push(UnresolvedTable {
                        source: TableSource::PipeVariant {
                            standard: standard.to_string(),
                            series: series.to_string(),
                        },
                        reason: format!("pipe series '{series}' is not in the current catalog"),
                    });
                    warnings.push(format!(
                        "pipe series '{series}' is not in the current catalog"
                    ));
                    changed = true;
                }
            }
        }
    }

    // Pumps: a full curve is already the project copy. An empty curve is left
    // unresolved (the solver fails closed) and is never filled from a library
    // during migration.
    for pump in project.network.pumps.values() {
        if pump.curve.is_empty() {
            continue;
        }
        let source = match &pump.catalog_ref {
            Some(id) if !id.trim().is_empty() => TableSource::PumpCatalog {
                file: "project".to_string(),
                pump_id: id.clone(),
            },
            _ => TableSource::Manual {
                note: "pump curve in the project".to_string(),
            },
        };
        let snapshot = pump_snapshot_from_curve(
            pump.catalog_ref.clone().unwrap_or_default(),
            pump.label.clone(),
            &pump.curve,
            None,
            source,
            "project",
            "migration",
        );
        sources.push(format!("pump {}", snapshot.name));
        project.tables.set_pump(snapshot);
        changed = true;
    }

    // Premix: the fitted `PremixRef` is the solver's full input.
    if let Some(foam) = &project.header.foam {
        if let Some(reference) = &foam.premix {
            let snapshot = premix_snapshot(reference.clone(), Vec::new(), "project", "migration");
            sources.push(format!("premix {}", snapshot.reference.name));
            project.tables.set_premix(snapshot);
            changed = true;
        }
    }

    if changed {
        project.tables.migrated.get_or_insert(MigrationRecord {
            from_schema: 1,
            at_unix_s: now_unix_s(),
            sources,
            warnings: warnings.clone(),
        });
    }
    warnings
}

/// Fill the project copy from a drawing's referenced table **at import
/// time**. Same rule as migration: a missing reference is unresolved, never a
/// silent switch to the built-in table.
pub fn fill_imported_tables(project: &mut Project, library: Option<&AequivalFile>) -> Vec<String> {
    migrate_native_tables(project, library)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn built_in_table_converts_with_all_columns() {
        let snapshot = native_default_table();
        let row = snapshot.row(50).expect("DN 50");
        assert_eq!(row.inner_diameter_mm, 53.0);
        assert_eq!(row.tee_m, 2.91);
        assert_eq!(row.elbow_welded_m, 0.69);
        assert_eq!(row.elbow_screwed_m, 1.46);
        assert_eq!(row.gate_m, 0.38);
        assert_eq!(row.check_m, 2.42);
        assert!(!snapshot.provenance.content_hash.is_empty());
    }

    #[test]
    fn native_default_is_one_place() {
        let a = native_default_tables();
        let b = native_default_tables();
        assert_eq!(
            a.equivalent_length.unwrap().provenance.content_hash,
            b.equivalent_length.unwrap().provenance.content_hash
        );
    }

    #[test]
    fn legacy_table_id_reads_dat_line27() {
        // A DAT import stores the conversion table in line
        // 27, not under the drawing key.
        let mut project = Project::new();
        project.legacy.insert(
            "dat.line27".to_string(),
            serde_json::json!({ "conversionTableID": 2 }),
        );
        assert_eq!(legacy_table_id(&project), Some(2));

        // The drawing reference still wins when both exist.
        project.legacy.insert(
            "dwg.project.conversionTableID".to_string(),
            serde_json::json!(1),
        );
        assert_eq!(legacy_table_id(&project), Some(1));
    }

    #[test]
    fn dat_table_reference_selects_the_named_table() {
        // Without a configured library the default table (id 2) is the
        // one table a DAT reference can resolve against.
        let mut project = Project::new();
        project.legacy.insert(
            "dat.line27".to_string(),
            serde_json::json!({ "conversionTableID": 2 }),
        );
        migrate_native_tables(&mut project, None);
        let table = project
            .tables
            .equivalent_length
            .as_ref()
            .expect("line 27 names the built-in table");
        assert!(table.provenance.name.contains("VdS"));
        assert!(project.tables.unresolved.is_empty());
    }

    #[test]
    fn migration_captures_an_arm_over_series_without_a_pipe_using_it() {
        // A sprinkler's arm-over may be the only element that names a pipe
        // series; the calculation must still find that series' inner diameter.
        let mut project = Project::new();
        let emitter_id = spri_model::EmitterId::new();
        let mut emitter = spri_model::Emitter::new(
            emitter_id,
            "S1",
            spri_model::EmitterKind::Sprinkler,
            spri_model::NodeId::new(),
        );
        emitter.connection = Some(spri_model::EmitterConnection {
            equivalent_length_m: 1.0,
            nominal_dn: 32,
            c_factor: None,
            height_m: 0.0,
            elbow_count: 0,
            series: Some("en10217".to_string()),
        });
        project.network.insert_emitter(emitter);

        migrate_native_tables_with_standard(&mut project, None, "VdS CEA 4001");
        assert!(
            project
                .tables
                .pipe_variants
                .iter()
                .any(|variant| variant.series == "en10217"),
            "arm-over series not captured: {:?}",
            project
                .tables
                .pipe_variants
                .iter()
                .map(|variant| variant.series.clone())
                .collect::<Vec<_>>()
        );
        assert_eq!(
            project.tables.pipe_inner_diameter_mm(Some("en10217"), 32),
            Some(37.8)
        );
    }
}

// ---------------------------------------------------------------------------
// Library comparison / update
// ---------------------------------------------------------------------------

/// One changed field of a project table compared with its library source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableChange {
    /// Human subject (`DN 50`).
    pub subject: String,
    /// Field name (`inner diameter`, `tee`, …).
    pub field: String,
    /// Project value.
    pub project: String,
    /// Current library value.
    pub library: String,
}

/// The result of comparing one project table with the current library.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TableStatus {
    /// No source recorded (manual/built-in table).
    NoSource,
    /// The source table is not in the current library.
    LibraryMissing,
    /// The values are identical.
    Same,
    /// The values differ; the project copy is untouched.
    Different(Vec<TableChange>),
}

/// Compare the project equivalent table with its AEQUIVAL source.
pub fn check_equivalent(project: &Project, library: &AequivalFile) -> TableStatus {
    let Some(snapshot) = &project.tables.equivalent_length else {
        return TableStatus::LibraryMissing;
    };
    let TableSource::Aequival { table_id, .. } = snapshot.provenance.source else {
        return TableStatus::NoSource;
    };
    let Some(table) = library.tables.iter().find(|table| table.id == table_id) else {
        return TableStatus::LibraryMissing;
    };
    let mut changes = Vec::new();
    for row in table.rows() {
        let Some(existing) = snapshot.row(row.dn) else {
            changes.push(TableChange {
                subject: format!("DN {}", row.dn),
                field: "row".to_string(),
                project: "absent".to_string(),
                library: "present".to_string(),
            });
            continue;
        };
        let fields = [
            (
                "inner diameter (mm)",
                existing.inner_diameter_mm,
                row.inner_diameter_mm,
            ),
            ("tee (m)", existing.tee_m, row.tee_m),
            (
                "welded elbow (m)",
                existing.elbow_welded_m,
                row.elbow_welded_m,
            ),
            ("screwed elbow (m)", existing.elbow_screwed_m, row.elbow_m),
            ("gate valve (m)", existing.gate_m, row.gate_m),
            ("check valve (m)", existing.check_m, row.check_m),
            ("wet alarm valve (m)", existing.wet_alarm_m, row.wet_alarm_m),
            ("dry alarm valve (m)", existing.dry_alarm_m, row.dry_alarm_m),
            ("deluge valve (m)", existing.deluge_m, row.deluge_m),
        ];
        for (field, project_value, library_value) in fields {
            if (project_value - library_value).abs() > 1e-9 {
                changes.push(TableChange {
                    subject: format!("DN {}", row.dn),
                    field: field.to_string(),
                    project: format!("{project_value:.6}"),
                    library: format!("{library_value:.6}"),
                });
            }
        }
    }
    for row in &snapshot.rows {
        if table.rows().iter().all(|candidate| candidate.dn != row.dn) {
            changes.push(TableChange {
                subject: format!("DN {}", row.dn),
                field: "row".to_string(),
                project: "present".to_string(),
                library: "absent".to_string(),
            });
        }
    }
    if changes.is_empty() {
        TableStatus::Same
    } else {
        TableStatus::Different(changes)
    }
}

/// Replace the project equivalent table from the library, preserving the
/// source id and recording a new provenance/hash/date. Returns the number of
/// changed fields, or an error when the source is not an AEQUIVAL table.
pub fn update_equivalent_from_library(
    project: &mut Project,
    library: &AequivalFile,
) -> Result<usize, String> {
    let Some(snapshot) = &project.tables.equivalent_length else {
        return Err("the project has no equivalent-length table".to_string());
    };
    let TableSource::Aequival { table_id, .. } = snapshot.provenance.source else {
        return Err("the project table has no AEQUIVAL source to update from".to_string());
    };
    let table = library
        .tables
        .iter()
        .find(|table| table.id == table_id)
        .ok_or_else(|| format!("AEQUIVAL table ID {table_id} is not in the library"))?;
    let changed = match check_equivalent(project, library) {
        TableStatus::Different(changes) => changes.len(),
        TableStatus::Same => 0,
        TableStatus::LibraryMissing => return Err(format!("AEQUIVAL table ID {table_id} missing")),
        TableStatus::NoSource => return Err("table has no AEQUIVAL source".to_string()),
    };
    let source = TableSource::Aequival {
        file: "AEQUIVAL.dat".to_string(),
        table_id,
    };
    let snapshot = from_equivalent_table(table, source, "library", "update from library");
    project.tables.set_equivalent_table(snapshot);
    Ok(changed)
}

/// A short human summary of a [`TableStatus`] for the library notice.
pub fn status_text(status: &TableStatus) -> String {
    match status {
        TableStatus::NoSource => "project table has no library source".to_string(),
        TableStatus::LibraryMissing => "library source is not available".to_string(),
        TableStatus::Same => "project table matches the library".to_string(),
        TableStatus::Different(changes) => {
            format!(
                "project table differs from the library ({} change(s))",
                changes.len()
            )
        }
    }
}
