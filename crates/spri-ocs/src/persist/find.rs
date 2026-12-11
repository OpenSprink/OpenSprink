//! Discovery of entities stamped with the `SPRINKLER_OCS` XDATA application.
//!
//! Uses the API v14 `query_entities` filter: the host filters by XDATA
//! application and pages the result, so the
//! plugin never walks the whole drawing to find its own entities.

use ocs_plugin_api::host::{Handle, HostApi};

use super::{EntityStamp, PersistError, XDATA_APP};

/// Page size requested from [`HostApi::query_entities`].
///
/// The API caps a page at 10 000 entities (`host.rs`, `query_entities` docs).
pub const QUERY_PAGE_LIMIT: u64 = 10_000;

/// One stamped drawing entity.
#[derive(Debug, Clone, PartialEq)]
pub struct StampedEntity {
    /// Drawing handle of the entity.
    pub handle: Handle,
    /// Parsed identity stamp.
    pub stamp: EntityStamp,
}

/// Find every entity carrying a `SPRINKLER_OCS` XDATA record.
///
/// # Errors
/// [`PersistError::Query`] when the host rejects the query,
/// [`PersistError::QueryStalled`] when paging does not advance, and
/// [`PersistError::BadEntityStamp`] when an entity's record is malformed.
pub fn find_stamped_entities(host: &mut dyn HostApi) -> Result<Vec<StampedEntity>, PersistError> {
    find_stamped_entities_paged(host, QUERY_PAGE_LIMIT)
}

/// Paged implementation; `page_limit` is a parameter so tests can force a
/// multi-page walk without creating ten thousand entities.
pub(crate) fn find_stamped_entities_paged(
    host: &mut dyn HostApi,
    page_limit: u64,
) -> Result<Vec<StampedEntity>, PersistError> {
    let mut found = Vec::new();
    let mut offset = 0u64;

    loop {
        let query =
            format!(r#"{{"xdata_app":"{XDATA_APP}","offset":{offset},"limit":{page_limit}}}"#);
        let page = host.query_entities(&query).map_err(PersistError::Query)?;

        for entity in &page.entities {
            let handle = entity.common().handle;
            // The query already returned the entity; use its embedded record
            // when present (one frame) and fall back to the per-handle read.
            let stamp = if let Some(record) = entity.common().extended_data.get_record(XDATA_APP) {
                EntityStamp::from_record(record)
            } else if let Some(record) = host.read_record(handle, XDATA_APP) {
                EntityStamp::from_record(record)
            } else {
                continue;
            };

            let stamp = stamp.map_err(|source| PersistError::BadEntityStamp {
                handle: format!("{handle}"),
                source: Box::new(source),
            })?;
            found.push(StampedEntity { handle, stamp });
        }

        match page.next_offset {
            Some(next) if next > offset => offset = next,
            Some(next) => return Err(PersistError::QueryStalled { offset: next }),
            None => break,
        }
    }

    Ok(found)
}

/// Give copied plugin elements their own ids.
///
/// OCS Copy/Array duplicates an element with its stamp, so every copy carries the source
/// element's id: a set of copied sprinklers counted as one sprinkler to the calculation and
/// one member to the design-area pick, and copied pipes merged into one. The element with
/// the lowest handle
/// (the first copy) keeps its id; every later one with the same id gets a fresh one. Returns
/// the number of elements renumbered.
///
/// # Errors
/// [`PersistError`] when the stamps cannot be listed or written.
pub fn repair_duplicate_ids(host: &mut dyn HostApi) -> Result<usize, PersistError> {
    use super::EntityStamp;
    let mut found = find_stamped_entities(host)?;
    found.sort_by_key(|item| item.handle.value());
    let mut seen = std::collections::BTreeSet::new();
    let mut repaired = 0usize;
    for item in found {
        let key = match &item.stamp {
            EntityStamp::Pipe(stamp) => ("pipe", stamp.id.as_uuid()),
            EntityStamp::Emitter(stamp) => ("emitter", stamp.id.as_uuid()),
            EntityStamp::Valve(stamp) => ("valve", stamp.id.as_uuid()),
            EntityStamp::Supply(stamp) => ("supply", stamp.id.as_uuid()),
            EntityStamp::Pump(stamp) => ("pump", stamp.id.as_uuid()),
            _ => continue,
        };
        if seen.insert(key) {
            continue;
        }
        let mut stamp = item.stamp.clone();
        match &mut stamp {
            EntityStamp::Pipe(stamp) => stamp.id = spri_model::PipeId::new(),
            EntityStamp::Emitter(stamp) => {
                stamp.id = spri_model::EmitterId::new();
                // A copy is not a member of the source element's design area.
                stamp.design_area_number = None;
            }
            EntityStamp::Valve(stamp) => stamp.id = spri_model::ValveId::new(),
            EntityStamp::Supply(stamp) => stamp.id = spri_model::SupplyId::new(),
            EntityStamp::Pump(stamp) => stamp.id = spri_model::PumpId::new(),
            _ => continue,
        }
        super::write_stamp(host, item.handle, &stamp)?;
        repaired += 1;
    }
    Ok(repaired)
}

/// Mark entities as reference-only display, after all of them were added and stamped.
///
/// Out of process a successful `set_reference_only` drops the plugin's cached copy of the
/// drawing, so the next read fetches the whole drawing again. Marking each display entity
/// right after adding it therefore re-fetched a 30 000-entity drawing once per entity (a
/// calculation spent two minutes in its labels). Callers add and stamp everything first and
/// mark the handles here at the end: one re-fetch instead of thousands.
pub fn mark_reference_only(host: &mut dyn HostApi, handles: &[Handle]) {
    for handle in handles {
        let _ = host.set_reference_only(*handle, true);
    }
}

/// Remove many entities at once.
///
/// Out of process every `remove_entity` is a host round trip with its own redraw bookkeeping
/// (about 4 ms each on a large plan), so thousands of removals took minutes. Above a small
/// count the entities are selected and erased with one `ERASE`; whatever is still there
/// afterwards (a host without `run_command`/selection writes) is removed one by one.
pub fn remove_entities(host: &mut dyn HostApi, handles: &[Handle]) {
    const BULK_FROM: usize = 64;
    if handles.len() >= BULK_FROM {
        let before = host.selection();
        if host.set_selection(handles).is_ok() {
            let _ = host.run_command(ocs_plugin_api::host::CommandRequest::RunQuiet {
                line: "ERASE".to_string(),
            });
            let _ = host.set_selection(
                &before
                    .into_iter()
                    .filter(|handle| host.document().get_entity(*handle).is_some())
                    .collect::<Vec<_>>(),
            );
        }
    }
    for handle in handles {
        if host.document().get_entity(*handle).is_some() {
            host.remove_entity(*handle);
        }
    }
}

/// A drawing was opened since the last plugin command (true at plugin start).
static DOCUMENT_OPENED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// `HostNotification::DocumentOpened`: re-mark the display at the next command.
pub fn note_document_opened() {
    DOCUMENT_OPENED.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// Mark the result and label display reference-only again after a drawing was opened.
///
/// The reference-only mark lives in the host's memory only; a reopened drawing had every
/// colour overlay line pickable on top of its pipe, so clicks selected the overlay.
pub fn remark_display_after_open(host: &mut dyn HostApi) {
    if !DOCUMENT_OPENED.swap(false, std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    let Ok(stamped) = find_stamped_entities(host) else {
        return;
    };
    let display: Vec<Handle> = stamped
        .into_iter()
        .filter(|item| matches!(item.stamp, EntityStamp::Result(_)))
        .map(|item| item.handle)
        .collect();
    mark_reference_only(host, &display);
}
