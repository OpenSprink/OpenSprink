//! Stable element identifiers (UUID v4 newtypes).
//!
//! Every network element carries a [`NodeId`]/[`PipeId`]/… so labels, results and
//! CAD entities can link without coordinate matching.
//! The *presentation* number/label (legacy `R1.2`, node names from `.SPR`) lives
//! on the element itself, not here — ids are never user-visible.
//!
//! Ids deliberately have **no `Default` impl**: `Default` that returns a fresh
//! random UUID would be non-deterministic and would silently break any
//! `#[derive(Default)]` user. Use [`NodeId::new`] for a random id,
//! [`NodeId::from_uuid`] to wrap a known UUID, or [`NodeId::nil`] for an
//! explicit placeholder.

use serde::{Deserialize, Serialize};
use std::fmt;
use uuid::Uuid;

macro_rules! define_id {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(Uuid);

        // No `Default`: a Default returning a random UUID is surprising and
        // would make `#[derive(Default)]` non-deterministic. Use `new()` for
        // random ids or `nil()` for a
        // placeholder — hence the allow below.
        #[allow(clippy::new_without_default)]
        impl $name {
            /// New random (UUID v4) id.
            pub fn new() -> Self {
                Self(Uuid::new_v4())
            }

            /// The nil (all-zero) UUID — a deterministic placeholder id for
            /// callers that need a sentinel. Never produced by [`Self::new`].
            pub fn nil() -> Self {
                Self(Uuid::nil())
            }

            /// Id from an existing UUID.
            pub fn from_uuid(uuid: Uuid) -> Self {
                Self(uuid)
            }

            /// The wrapped UUID.
            pub fn as_uuid(self) -> Uuid {
                self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{}", self.0)
            }
        }

        impl From<Uuid> for $name {
            fn from(uuid: Uuid) -> Self {
                Self(uuid)
            }
        }

        impl From<$name> for Uuid {
            fn from(id: $name) -> Self {
                id.0
            }
        }
    };
}

define_id!(
    /// Node id (Knoten).
    NodeId
);
define_id!(
    /// Pipe id (Rohr).
    PipeId
);
define_id!(
    /// Emitter id — sprinkler/nozzle/hydrant/external element (Sprinkler/Düse/Hydrant/externes Element).
    EmitterId
);
define_id!(
    /// Pump id (Pumpe).
    PumpId
);
define_id!(
    /// Water-supply id (Einspeisung/Versorgung).
    SupplyId
);
define_id!(
    /// Valve id (Ventil).
    ValveId
);
define_id!(
    /// Design-area id (Wirkfläche).
    DesignAreaId
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_unique_and_roundtrip_json() {
        let a = NodeId::new();
        let b = NodeId::new();
        assert_ne!(a, b);

        let json = serde_json::to_string(&a).unwrap();
        let back: NodeId = serde_json::from_str(&json).unwrap();
        assert_eq!(a, back);
        assert_eq!(a.to_string(), json.trim_matches('"'));
    }

    #[test]
    fn uuid_conversions() {
        let uuid = Uuid::new_v4();
        let id: PipeId = uuid.into();
        assert_eq!(Uuid::from(id), uuid);
        assert_eq!(PipeId::from_uuid(uuid), id);
    }
}
