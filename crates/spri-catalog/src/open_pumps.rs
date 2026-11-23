//! Open manufacturer pump catalogs, compiled into the binary.
//!
//! Public manufacturer curves are stored in
//! `data/pumps/<manufacturer>.json` (native pump-catalog JSON, schema v2,
//! with a [`PumpSource`] on every record). This module embeds those files with
//! [`include_str!`] and exposes them **beside** the existing catalog as
//! additional, selectable sources.
//!
//! Nothing here changes a default: [`crate::pumps::PumpCatalog`] remains the
//! user catalog (`~/.config/OpenSprink/pumps.json`), and the built-in data
//! stays untouched. Selecting an open source is a separate caller
//! decision before publishing.
//!
//! Files and id ranges (from the data directory's README; ids are unique per file):
//!
//! | manufacturer | file | ids |
//! |---|---|---|
//! | KSB | `ksb.json` | 1–99 |
//! | Grundfos | `grundfos.json` | 101–199 |
//! | Wilo | `wilo.json` | 201–299 |
//! | Ebara | `ebara.json` | 301–399 |
//! | SPP | `spp.json` | 401–499 |
//!
//! German: *Pumpenkennlinie* (pump characteristic curve),
//! *Herstellerkatalog* (manufacturer catalog).

use crate::pumps::{PumpCatalog, PumpError, PumpSource};

/// Metadata of one compiled-in open pump source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpenPumpFile {
    /// Manufacturer as printed on the datasheet.
    pub manufacturer: &'static str,
    /// File name inside `data/pumps/`.
    pub file: &'static str,
    /// Inclusive id range used by this file's records.
    pub id_range: (u32, u32),
}

/// The open pump sources, listed by manufacturer (registry order).
pub const OPEN_PUMP_FILES: [OpenPumpFile; 5] = [
    OpenPumpFile {
        manufacturer: "KSB",
        file: "ksb.json",
        id_range: (1, 99),
    },
    OpenPumpFile {
        manufacturer: "Grundfos",
        file: "grundfos.json",
        id_range: (101, 199),
    },
    OpenPumpFile {
        manufacturer: "Wilo",
        file: "wilo.json",
        id_range: (201, 299),
    },
    OpenPumpFile {
        manufacturer: "Ebara",
        file: "ebara.json",
        id_range: (301, 399),
    },
    OpenPumpFile {
        manufacturer: "SPP",
        file: "spp.json",
        id_range: (401, 499),
    },
];

/// Raw file contents, aligned with [`OPEN_PUMP_FILES`].
const FILES: [&str; OPEN_PUMP_FILES.len()] = [
    include_str!("../data/pumps/ksb.json"),
    include_str!("../data/pumps/grundfos.json"),
    include_str!("../data/pumps/wilo.json"),
    include_str!("../data/pumps/ebara.json"),
    include_str!("../data/pumps/spp.json"),
];

/// One loaded open pump source: its catalog plus the registry metadata.
#[derive(Debug, Clone, PartialEq)]
pub struct OpenPumpCatalog {
    /// Registry entry of the file (manufacturer, name, id range).
    pub info: OpenPumpFile,
    /// Parsed catalog (native JSON, SI units, records carry their source).
    pub catalog: PumpCatalog,
}

impl OpenPumpCatalog {
    /// Published source of the record with this id, if present.
    pub fn source_for(&self, id: u32) -> Option<&PumpSource> {
        self.catalog.get(id).and_then(|entry| entry.source.as_ref())
    }
}

/// Errors of the open pump registry.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum OpenPumpError {
    /// A compiled-in file is not valid native pump-catalog JSON.
    #[error("{file}: {source}")]
    Catalog {
        /// File name (`ksb.json` …).
        file: &'static str,
        /// Native loader error.
        #[source]
        source: PumpError,
    },

    /// A record has no `source` citation (the open data must be traceable).
    #[error("{file}: pump {id} has no source block")]
    MissingSource {
        /// File name.
        file: &'static str,
        /// Record id.
        id: u32,
    },

    /// No open source is registered under that manufacturer name.
    #[error("no open pump catalog for manufacturer `{manufacturer}`")]
    UnknownManufacturer {
        /// Requested manufacturer (case-insensitive match).
        manufacturer: String,
    },
}

/// Loads every compiled-in open pump source, listed by manufacturer.
///
/// # Errors
/// [`OpenPumpError`] when a file is malformed or a record lacks its source.
/// The files are part of the crate, so this is a build-time data bug.
pub fn open_pump_catalogs() -> Result<Vec<OpenPumpCatalog>, OpenPumpError> {
    OPEN_PUMP_FILES
        .iter()
        .copied()
        .zip(FILES.iter().copied())
        .map(|(info, text)| {
            let catalog =
                PumpCatalog::from_json(text).map_err(|source| OpenPumpError::Catalog {
                    file: info.file,
                    source,
                })?;
            for entry in &catalog.pumps {
                if entry.source.is_none() {
                    return Err(OpenPumpError::MissingSource {
                        file: info.file,
                        id: entry.id,
                    });
                }
            }
            Ok(OpenPumpCatalog { info, catalog })
        })
        .collect()
}

/// Loads one open source by manufacturer (case-insensitive).
///
/// # Errors
/// [`OpenPumpError::UnknownManufacturer`] when no source matches, or any
/// error from [`open_pump_catalogs`].
pub fn open_pump_catalog(manufacturer: &str) -> Result<OpenPumpCatalog, OpenPumpError> {
    open_pump_catalogs()?
        .into_iter()
        .find(|source| {
            source
                .info
                .manufacturer
                .eq_ignore_ascii_case(manufacturer.trim())
        })
        .ok_or_else(|| OpenPumpError::UnknownManufacturer {
            manufacturer: manufacturer.to_string(),
        })
}

/// Loads all open sources into **one** catalog, for a single selectable
/// "open manufacturer data" entry in a catalog chooser.
///
/// Ids do not collide (see [`OPEN_PUMP_FILES`]) and groups are remapped by
/// label, so the merge has no conflicts. The result is a fresh catalog; no
/// existing catalog or default is modified.
///
/// # Errors
/// Any error from [`open_pump_catalogs`].
pub fn open_pumps_combined() -> Result<PumpCatalog, OpenPumpError> {
    let mut combined = PumpCatalog::new();
    for source in open_pump_catalogs()? {
        combined.merge(&source.catalog, crate::pumps::MergePolicy::Skip);
    }
    Ok(combined)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_lists_every_file_by_manufacturer() {
        assert_eq!(OPEN_PUMP_FILES.len(), FILES.len());
        assert_eq!(
            OPEN_PUMP_FILES
                .iter()
                .map(|file| file.manufacturer)
                .collect::<Vec<_>>(),
            vec!["KSB", "Grundfos", "Wilo", "Ebara", "SPP"]
        );
    }

    #[test]
    fn every_compiled_file_loads_and_keeps_its_source() {
        let sources = open_pump_catalogs().expect("open pump data");
        assert_eq!(sources.len(), OPEN_PUMP_FILES.len());
        for source in sources {
            assert!(!source.catalog.pumps.is_empty());
            for entry in &source.catalog.pumps {
                assert!(
                    entry
                        .source
                        .as_ref()
                        .is_some_and(|source| source.url.starts_with("https://")),
                    "{} pump {} lacks a public source",
                    source.info.file,
                    entry.id
                );
            }
        }
    }

    #[test]
    fn lookup_is_case_insensitive_and_combined_ids_do_not_collide() {
        let wilo = open_pump_catalog("wilo").expect("Wilo source");
        assert_eq!(wilo.info.file, "wilo.json");
        assert!(open_pump_catalog("nonexistent").is_err());

        let combined = open_pumps_combined().expect("combined catalog");
        let mut ids: Vec<u32> = combined.pumps.iter().map(|pump| pump.id).collect();
        ids.sort_unstable();
        let unique = ids.len();
        ids.dedup();
        assert_eq!(ids.len(), unique, "combined ids must be unique");
        assert_eq!(
            combined.pumps.len(),
            open_pump_catalogs()
                .expect("sources")
                .iter()
                .map(|source| source.catalog.pumps.len())
                .sum::<usize>()
        );
    }
}
