//! Deterministic import ids.
//!
//! Random UUID v4 ids would be a problem: the network is stored in id-keyed
//! [`BTreeMap`](std::collections::BTreeMap)s, so the element order — and with
//! it the solver's iteration path and the last digits of the results — would
//! change from run to run. The same file must always produce the same project,
//! bit for bit.
//!
//! ## Scheme
//!
//! Every id is a **UUID v5** (RFC 4122 name-based, SHA-1) with a fixed
//! namespace and a stable name:
//!
//! ```text
//! fingerprint = UUIDv5(NS_FILE, stable rendering of the decoded input)
//! id          = UUIDv5(NS_ELEMENT, fingerprint ‖ 0 ‖ kind ‖ 0 ‖ legacy key)
//! ```
//!
//! * `kind` is the element class (`node`, `pipe`, `emitter`, `supply`,
//!   `design-area`) and `legacy key` is the element's presentation identity
//!   (node number, `R 3-2` pipe designation, `S…` sprinkler number, `E0`,
//!   coverage column name) — both are unique per project by construction (the
//!   importers enforce that).
//! * The fingerprint covers the **whole decoded input**, so two files with
//!   different content never share an id, while importing the same file twice
//!   gives identical ids (and therefore an identical project).
//! * The rendering is the type's derived `Debug` form: all decoded input
//!   types are plain structs/`Vec`s with fixed field order (no hash maps), so
//!   it is deterministic. It is only hashed, never parsed.

use spri_model::ids::{DesignAreaId, EmitterId, NodeId, PipeId, SupplyId};
use uuid::Uuid;

/// Namespace of the per-file fingerprint (a fixed constant of the importer).
const NS_FILE: Uuid = Uuid::from_u128(0x6f9f_5b1e_2f3a_4c7d_9e10_1122_3344_5566);

/// Namespace of the element ids (a fixed constant of the importer).
const NS_ELEMENT: Uuid = Uuid::from_u128(0x1a2b_3c4d_5e6f_7081_92a3_b4c5_d6e7_f809);

/// Deterministic id source for one imported file.
///
/// Create it once per import from the decoded input (see the module docs) and
/// derive every element id through it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImportIds {
    /// UUID v5 over the whole decoded input.
    fingerprint: Uuid,
}

impl ImportIds {
    /// Fingerprint of a decoded input from its stable `Debug` rendering.
    ///
    /// Use this when the importer receives parsed data (both legacy
    /// importers do); the decoded types are plain data structures, so the
    /// rendering depends only on the file's content.
    pub fn from_debug(input: &impl std::fmt::Debug) -> Self {
        Self {
            fingerprint: Uuid::new_v5(&NS_FILE, format!("{input:?}").as_bytes()),
        }
    }

    /// Fingerprint of a file from its raw bytes.
    pub fn from_bytes(bytes: &[u8]) -> Self {
        Self {
            fingerprint: Uuid::new_v5(&NS_FILE, bytes),
        }
    }

    /// The per-file fingerprint (stable for one file, different for different
    /// content) — exposed for tests and diagnostics.
    pub fn fingerprint(&self) -> Uuid {
        self.fingerprint
    }

    /// `UUIDv5(NS_ELEMENT, fingerprint ‖ 0 ‖ kind ‖ 0 ‖ key)`.
    fn derive(&self, kind: &str, key: &str) -> Uuid {
        let mut material = Vec::with_capacity(16 + kind.len() + key.len() + 2);
        material.extend_from_slice(self.fingerprint.as_bytes());
        material.push(0);
        material.extend_from_slice(kind.as_bytes());
        material.push(0);
        material.extend_from_slice(key.as_bytes());
        Uuid::new_v5(&NS_ELEMENT, &material)
    }

    /// Node id (Knoten) for the legacy node number/name.
    pub fn node(&self, key: impl std::fmt::Display) -> NodeId {
        NodeId::from_uuid(self.derive("node", &key.to_string()))
    }

    /// Pipe id (Rohr) for the legacy pipe designation (`R 3-2`).
    pub fn pipe(&self, key: impl std::fmt::Display) -> PipeId {
        PipeId::from_uuid(self.derive("pipe", &key.to_string()))
    }

    /// Emitter id (Sprinkler/Düse/Hydrant) for the legacy emitter number.
    pub fn emitter(&self, key: impl std::fmt::Display) -> EmitterId {
        EmitterId::from_uuid(self.derive("emitter", &key.to_string()))
    }

    /// Supply id (Einspeisepunkt) for the legacy supply designation.
    pub fn supply(&self, key: impl std::fmt::Display) -> SupplyId {
        SupplyId::from_uuid(self.derive("supply", &key.to_string()))
    }

    /// Pump id (Pumpe) for the drawing handle.
    pub fn pump(&self, key: impl std::fmt::Display) -> spri_model::PumpId {
        spri_model::PumpId::from_uuid(self.derive("pump", &key.to_string()))
    }

    /// Valve id (Ventil) for the drawing handle.
    pub fn valve(&self, key: impl std::fmt::Display) -> spri_model::ValveId {
        spri_model::ValveId::from_uuid(self.derive("valve", &key.to_string()))
    }

    /// Design-area id (Wirkfläche) for the coverage column name.
    pub fn design_area(&self, key: impl std::fmt::Display) -> DesignAreaId {
        DesignAreaId::from_uuid(self.derive("design-area", &key.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_input_same_ids_and_different_input_different_ids() {
        let a = ImportIds::from_debug(&("project", 1, vec![1.0, 2.0]));
        let b = ImportIds::from_debug(&("project", 1, vec![1.0, 2.0]));
        let c = ImportIds::from_debug(&("project", 1, vec![1.0, 2.5]));
        assert_eq!(a, b, "same input → same fingerprint");
        assert_ne!(a, c, "different input → different fingerprint");
        assert_eq!(a.node("R1"), b.node("R1"));
        assert_ne!(a.node("R1"), a.node("R2"));
        assert_ne!(
            a.node("R1").as_uuid(),
            a.pipe("R1").as_uuid(),
            "ids differ per element kind"
        );
        // stable across calls (no randomness)
        assert_eq!(a.node("R1"), a.node("R1"));
    }
}
